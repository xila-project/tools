use std::{
    fs::{File, Metadata},
    io::{self, Write},
    path::Path,
    time::Duration,
};

use console::{EntryKind, Session, TransportKind};
use getargs_derive::{GetArgs, Subcommand};

use crate::Result;

mod directory;
mod transport;
use directory::DirectoryContent;
use transport::{Cancellation, Port};

type DeviceSession = Session<Port>;

/// Work with an authenticated Xila console.
#[derive(Debug, GetArgs)]
pub struct DeviceCommandLine<'a> {
    /// Serial port or pseudo terminal path.
    #[arg(long, value_name = "PORT")]
    port: &'a str,
    /// Serial speed in bits per second.
    #[arg(long, value_name = "RATE", default_value_t = 115_200)]
    baud_rate: u32,
    /// Device idle timeout in seconds.
    #[arg(long, value_name = "SECONDS", default_value_t = 10)]
    timeout: u16,
    /// Allow full frames on a pseudo terminal.
    #[arg(long)]
    pseudo_terminal: bool,
    #[command(subcommand)]
    command: DeviceCommand<'a>,
}

#[derive(Debug, Subcommand)]
pub enum DeviceCommand<'a> {
    /// Copy a local file to the device.
    ///
    /// A new device file gets the permission bits of SOURCE. An existing device
    /// file keeps its bits. Use `--mode` to set other bits.
    Push {
        /// Octal permission bits of the device file, also when it exists.
        /// Without this option, a new file gets the bits of SOURCE and an
        /// existing file keeps its bits. Windows files have no such bits, and
        /// the device selects the bits of a new file.
        #[arg(long, value_name = "MODE")]
        mode: Option<&'a str>,
        #[arg(value_name = "SOURCE")]
        source: &'a str,
        #[arg(value_name = "DESTINATION")]
        destination: &'a str,
    },
    /// Copy the content of a local directory to a device directory.
    ///
    /// The command creates the missing directories below the parent of
    /// DESTINATION with the shell of the device. It replaces the files that
    /// exist and keeps the other ones. The permission bits are as for `push`.
    PushDirectory {
        #[arg(value_name = "SOURCE")]
        source: &'a str,
        #[arg(value_name = "DESTINATION")]
        destination: &'a str,
    },
    /// Copy a device file to a new local file.
    Pull {
        #[arg(value_name = "SOURCE")]
        source: &'a str,
        #[arg(value_name = "DESTINATION")]
        destination: &'a str,
    },
    /// List a device directory.
    List {
        #[arg(value_name = "REMOTE")]
        remote: &'a str,
    },
    /// Show the kind and size of a device path.
    Metadata {
        #[arg(value_name = "REMOTE")]
        remote: &'a str,
    },
    /// Remove a device file or an empty directory.
    Remove {
        #[arg(value_name = "REMOTE")]
        remote: &'a str,
    },
    /// Run an executable and display its output.
    Run {
        /// Executable name or absolute path on the device.
        #[arg(value_name = "EXECUTABLE")]
        executable: &'a str,
        /// Arguments passed after `--`.
        #[arg(last, value_name = "ARGUMENT")]
        arguments: Vec<&'a str>,
    },
}

/// A local file to copy to the device.
struct Upload {
    input: File,
    size: u64,
    /// Bits of `--mode`.
    given: Option<u16>,
    /// Bits of the local file.
    source: Option<u16>,
}

impl Upload {
    fn open(source: &Path, given: Option<u16>) -> io::Result<Self> {
        let mut options = File::options();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NONBLOCK);
        }
        let input = options.open(source)?;
        let metadata = input.metadata()?;
        if !metadata.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "The local source must be a regular file.",
            ));
        }
        Ok(Self {
            input,
            size: metadata.len(),
            given,
            source: permission_bits(&metadata),
        })
    }

    fn send(mut self, session: &mut DeviceSession, remote: &str) -> io::Result<()> {
        let size = self.size;
        // The device keeps the bits of a file that it replaces when the
        // request has no mode.
        let mode = match self.given {
            Some(mode) => Some(mode),
            None => match self.source {
                Some(mode) if !is_file(session, remote)? => Some(mode),
                _ => None,
            },
        };
        match mode {
            Some(mode) => eprintln!("Uploading {size} bytes with mode {mode:03o}."),
            None => eprintln!("Uploading {size} bytes."),
        }
        session.push(remote, size, mode, &mut self.input, progress("Sent"))?;
        eprintln!("Uploaded and verified {size} bytes.");
        Ok(())
    }
}

enum PreparedCommand<'a> {
    Push(&'a str, Upload),
    PushDirectory(DirectoryContent),
    Pull(&'a str, &'a str, tempfile::NamedTempFile),
    List(&'a str),
    Metadata(&'a str),
    Remove(&'a str),
    Run(&'a str, Vec<&'a str>),
}

impl<'a> PreparedCommand<'a> {
    fn prepare(command: DeviceCommand<'a>) -> io::Result<Self> {
        Ok(match command {
            DeviceCommand::Push {
                mode,
                source,
                destination,
            } => {
                let mode = mode.map(parse_mode).transpose()?;
                Self::Push(destination, Upload::open(Path::new(source), mode)?)
            }
            DeviceCommand::PushDirectory {
                source,
                destination,
            } => Self::PushDirectory(DirectoryContent::read(Path::new(source), destination)?),
            DeviceCommand::Pull {
                source,
                destination,
            } => {
                // Fail before the download. A link counts as a destination.
                if Path::new(destination).symlink_metadata().is_ok() {
                    return Err(io::Error::new(
                        io::ErrorKind::AlreadyExists,
                        "The local destination already exists.",
                    ));
                }
                let parent = Path::new(destination)
                    .parent()
                    .filter(|parent| !parent.as_os_str().is_empty())
                    .unwrap_or(Path::new("."));
                let file = tempfile::NamedTempFile::new_in(parent)?;
                Self::Pull(source, destination, file)
            }
            DeviceCommand::List { remote } => Self::List(remote),
            DeviceCommand::Metadata { remote } => Self::Metadata(remote),
            DeviceCommand::Remove { remote } => Self::Remove(remote),
            DeviceCommand::Run {
                executable,
                arguments,
            } => Self::Run(executable, arguments),
        })
    }

    fn execute(self, session: &mut DeviceSession, cancellation: Cancellation) -> io::Result<i32> {
        let mut output = io::stdout().lock();
        match self {
            Self::Push(remote, upload) => upload.send(session, remote)?,
            Self::PushDirectory(content) => {
                for directory in &content.directories {
                    directory::create(session, directory)?;
                }
                for (local, remote) in &content.files {
                    eprintln!("Copying to {remote}.");
                    Upload::open(local, None)?.send(session, remote)?;
                }
            }
            Self::Pull(remote, local, mut file) => {
                eprintln!("Downloading {remote}.");
                let size = session.pull(remote, &mut file, progress("Received"))?;
                cancellation.check()?;
                file.persist_noclobber(local).map_err(|error| error.error)?;
                eprintln!("Downloaded and verified {size} bytes.");
            }
            Self::List(remote) => session.list(remote, |name, statistics| {
                writeln!(
                    output,
                    "{:?}\t{}\t{name:?}",
                    statistics.kind, statistics.size
                )
            })?,
            Self::Metadata(remote) => {
                let statistics = session.statistics(remote)?;
                writeln!(output, "{:?}\t{}", statistics.kind, statistics.size)?;
            }
            Self::Remove(remote) => session.remove(remote)?,
            Self::Run(executable, arguments) => {
                return session.run(executable, &arguments, &mut output);
            }
        }
        Ok(0)
    }
}

/// Whether `remote` is a file on the device. The session stays usable when
/// nothing has this path.
fn is_file(session: &mut DeviceSession, remote: &str) -> io::Result<bool> {
    match session.statistics(remote) {
        Ok(statistics) => Ok(statistics.kind == EntryKind::File),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn parse_mode(text: &str) -> io::Result<u16> {
    u16::from_str_radix(text, 8)
        .ok()
        .filter(|mode| *mode <= 0o777)
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "The mode must be an octal number from 0 to 777.",
            )
        })
}

/// The read, write and execute bits of a local file.
#[cfg(unix)]
fn permission_bits(metadata: &Metadata) -> Option<u16> {
    use std::os::unix::fs::PermissionsExt;
    Some((metadata.permissions().mode() & 0o777) as u16)
}

#[cfg(not(unix))]
fn permission_bits(_: &Metadata) -> Option<u16> {
    None
}

pub fn execute(arguments: DeviceCommandLine<'_>) -> Result<()> {
    if arguments.timeout == 0 || arguments.baud_rate == 0 {
        return Err("The baud rate and timeout must be greater than zero.".into());
    }
    let cancellation = Cancellation::listen()?;
    let command = PreparedCommand::prepare(arguments.command)?;
    let timeout = Duration::from_secs(u64::from(arguments.timeout));
    let transport_kind = if arguments.pseudo_terminal {
        TransportKind::PseudoTerminal
    } else {
        TransportKind::Serial
    };
    let port = Port::open(arguments.port, arguments.baud_rate, cancellation)
        .map_err(|error| format!("Cannot open {}: {error}", arguments.port))?;
    let mut session = Session::start_on_console_with_transport(port, transport_kind, timeout)
        .map_err(|error| {
            if console::is_no_shell_prompt(&error) {
                format!(
                    "No shell prompt on {}. Log in on the device console first.",
                    arguments.port
                )
            } else {
                format!("Cannot start the transfer session: {error}")
            }
        })?;
    match command
        .execute(&mut session, cancellation)
        .and_then(|status| {
            cancellation.check()?;
            Ok(status)
        }) {
        Ok(status) => {
            session.finish().map_err(transfer_error)?;
            if status != 0 {
                return Err(format!("The device executable exited with status {status}.").into());
            }
            Ok(())
        }
        Err(error) => {
            let _ = session.interrupt();
            Err(transfer_error(error))
        }
    }
}

fn transfer_error(error: io::Error) -> Box<dyn std::error::Error> {
    match error.kind() {
        io::ErrorKind::TimedOut => format!("The device transfer timed out: {error}").into(),
        _ => error.into(),
    }
}

fn progress(action: &str) -> impl FnMut(u64) {
    let mut next = 1;
    move |bytes| {
        if bytes >= next {
            eprintln!("{action} {bytes} bytes.");
            next = bytes.saturating_add(64 * 1024);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_device_operations_and_rejects_invalid_port_settings() {
        for (command, parameters) in [
            ("Push", &["push", "local", "/remote"][..]),
            ("Push", &["push", "--mode", "755", "local", "/remote"]),
            ("PushDirectory", &["push-directory", "local", "/remote"]),
            ("Pull", &["pull", "/remote", "local"]),
            ("Metadata", &["metadata", "/remote"]),
            ("Run", &["run", "program", "--", "--example"]),
        ] {
            let arguments = DeviceCommandLine::from_args(
                ["--port", "console", "--pseudo-terminal"]
                    .into_iter()
                    .chain(parameters.iter().copied()),
            )
            .unwrap();
            assert!(format!("{arguments:?}").contains(command));
            assert!(arguments.pseudo_terminal);
        }
        for alias in ["ls", "stat"] {
            let arguments = ["--port", "console", alias, "/remote"];
            assert!(DeviceCommandLine::from_args(arguments.into_iter()).is_err());
        }
        let incomplete = ["--port", "console", "push"];
        assert!(DeviceCommandLine::from_args(incomplete.into_iter()).is_err());
        let arguments = ["--port", "console", "--timeout", "0", "metadata", "/remote"];
        let error =
            execute(DeviceCommandLine::from_args(arguments.into_iter()).unwrap()).unwrap_err();
        assert!(error.to_string().contains("greater than zero"));
    }
}
