use std::{
    fs::File,
    io::{self, Write},
    path::Path,
    time::Duration,
};

use console::{Session, TransportKind};
use getargs_derive::{GetArgs, Subcommand};

use crate::Result;

type DeviceSession = Session<Box<dyn serialport::SerialPort>>;

/// Work with an authenticated Xila console running `transfer serve`.
#[derive(Debug, GetArgs)]
pub struct DeviceCommandLine<'a> {
    /// Serial port or pseudo terminal path.
    #[arg(long, value_name = "PORT")]
    port: &'a str,
    /// Serial speed in bits per second.
    #[arg(long, value_name = "RATE", default_value_t = 115_200)]
    baud_rate: u32,
    /// Wait for the device in seconds.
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
    Push(PushArguments<'a>),
    /// Copy a device file to a new local file.
    Pull(PullArguments<'a>),
    /// List a device directory.
    Ls(PathArguments<'a>),
    /// Show the kind and size of a device path.
    Stat(PathArguments<'a>),
    /// Remove a device file or an empty directory.
    Remove(PathArguments<'a>),
    /// Run an executable and display its output.
    Run(RunArguments<'a>),
}

#[derive(Debug, GetArgs)]
pub struct PushArguments<'a> {
    #[arg(value_name = "LOCAL")]
    local: &'a str,
    #[arg(value_name = "REMOTE")]
    remote: &'a str,
}

#[derive(Debug, GetArgs)]
pub struct PullArguments<'a> {
    #[arg(value_name = "REMOTE")]
    remote: &'a str,
    #[arg(value_name = "LOCAL")]
    local: &'a str,
}

#[derive(Debug, GetArgs)]
pub struct PathArguments<'a> {
    #[arg(value_name = "REMOTE")]
    remote: &'a str,
}

#[derive(Debug, GetArgs)]
pub struct RunArguments<'a> {
    /// Executable name or absolute path on the device.
    #[arg(value_name = "EXECUTABLE")]
    executable: &'a str,
    /// Arguments passed after `--`.
    #[arg(last, value_name = "ARGUMENT")]
    arguments: Vec<&'a str>,
}

pub fn execute(arguments: DeviceCommandLine<'_>) -> Result<()> {
    if arguments.timeout == 0 || arguments.baud_rate == 0 {
        return Err("The baud rate and timeout must be greater than zero.".into());
    }
    let timeout = Duration::from_secs(u64::from(arguments.timeout));
    let transport_kind = if arguments.pseudo_terminal {
        TransportKind::PseudoTerminal
    } else {
        TransportKind::Serial
    };
    let port = serialport::new(arguments.port, arguments.baud_rate)
        .preserve_dtr_on_open()
        .timeout(timeout)
        .open()
        .and_then(|port| port.clear(serialport::ClearBuffer::Input).map(|()| port))
        .map_err(|error| format!("Cannot open {}: {error}", arguments.port))?;
    let mut session = Session::connect(port, transport_kind, timeout).map_err(|error| {
        if matches!(error.kind(), io::ErrorKind::TimedOut | io::ErrorKind::UnexpectedEof) {
            format!("No response from the transfer responder on {}. Log in on the device and start 'transfer serve'.", arguments.port)
        } else {
            format!("Cannot start the transfer session: {error}")
        }
    })?;
    match execute_command(&mut session, arguments.command) {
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

fn execute_command(session: &mut DeviceSession, command: DeviceCommand<'_>) -> io::Result<i32> {
    let mut output = io::stdout().lock();
    match command {
        DeviceCommand::Push(arguments) => {
            let mut input = File::open(arguments.local)?;
            let metadata = input.metadata()?;
            if !metadata.is_file() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "The local source must be a regular file.",
                ));
            }
            let size = metadata.len();
            eprintln!("Uploading {size} bytes.");
            session.push(arguments.remote, size, &mut input, progress("Sent"))?;
            eprintln!("Uploaded and verified {size} bytes.");
        }
        DeviceCommand::Pull(arguments) => {
            let path = Path::new(arguments.local);
            let parent = path
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty());
            let mut file = tempfile::NamedTempFile::new_in(parent.unwrap_or(Path::new(".")))?;
            eprintln!("Downloading {}.", arguments.remote);
            let size = session.pull(arguments.remote, &mut file, progress("Received"))?;
            file.persist_noclobber(path).map_err(|error| error.error)?;
            eprintln!("Downloaded and verified {size} bytes.");
        }
        DeviceCommand::Ls(arguments) => session.list(arguments.remote, |name, statistics| {
            writeln!(
                output,
                "{:?}\t{}\t{name:?}",
                statistics.kind, statistics.size
            )
        })?,
        DeviceCommand::Stat(arguments) => {
            let statistics = session.statistics(arguments.remote)?;
            writeln!(output, "{:?}\t{}", statistics.kind, statistics.size)?;
        }
        DeviceCommand::Remove(arguments) => session.remove(arguments.remote)?,
        DeviceCommand::Run(arguments) => {
            return session.run(arguments.executable, &arguments.arguments, &mut output);
        }
    }
    Ok(0)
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
            ("Pull", &["pull", "/remote", "local"]),
            ("Stat", &["stat", "/remote"]),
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
        let incomplete = ["--port", "console", "push"];
        assert!(DeviceCommandLine::from_args(incomplete.into_iter()).is_err());
        let arguments = ["--port", "console", "--timeout", "0", "stat", "/remote"];
        let error =
            execute(DeviceCommandLine::from_args(arguments.into_iter()).unwrap()).unwrap_err();
        assert!(error.to_string().contains("greater than zero"));
    }
}
