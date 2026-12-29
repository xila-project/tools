use std::{
    fs::{self, File, Metadata},
    io::{self, Read, Write},
    path::Path,
    time::{Duration, SystemTime},
};

use console::{Answer, EntryKind, FrameLimit, Identity, Password, SessionState, Status};
use getargs_derive::{GetArgs, Subcommand};
use management::{Installation, Report, Settings, Step, TimeZone, Wifi};

use crate::Result;

mod connection;
mod directory;
mod transport;
use connection::{Connection, Failure, Printable};
use directory::DirectoryContent;
use transport::{Cancellation, Port};

/// Identify a connected device, sign in, copy files and run programs.
///
/// Without `--user`, the command uses the login of the person on the device
/// console. With it, the device must be at its login prompt.
#[derive(Debug, GetArgs)]
pub struct DeviceCommandLine<'a> {
    /// Serial port or pseudo terminal path.
    #[arg(long, value_name = "PORT")]
    port: &'a str,
    /// Serial speed in bits per second.
    #[arg(long, value_name = "RATE", default_value_t = console::BAUD_RATE)]
    baud_rate: u32,
    /// Device idle timeout in seconds.
    ///
    /// An operation on the applications has its own limits, at most 10 minutes.
    #[arg(long, value_name = "SECONDS", default_value_t = 10)]
    timeout: u16,
    /// Allow full frames on a pseudo terminal.
    #[arg(long)]
    pseudo_terminal: bool,
    /// Sign in with this account. The command asks for the password.
    #[arg(long, value_name = "NAME")]
    user: Option<&'a str>,
    /// Read the password from the first line of this file.
    #[arg(long, value_name = "FILE")]
    password_file: Option<&'a str>,
    #[command(subcommand)]
    command: DeviceCommand<'a>,
}

#[derive(Debug, Subcommand)]
pub enum DeviceCommand<'a> {
    /// Show the board, its firmware and the state of the session.
    ///
    /// This needs no sign-in at the login prompt. The size and the free space of the
    /// storage show only after a sign-in, and only when the firmware gives them.
    Identify,
    /// Create the first account of the device, a member of the group `sudo`.
    ///
    /// The command asks for a new password, or reads `--password-file`. The
    /// device refuses this when an account exists.
    CreateFirstAccount {
        #[arg(value_name = "NAME")]
        name: &'a str,
    },
    /// Allow management sessions on the device. This setting stays after a
    /// restart.
    ///
    /// The device must be at its login prompt, and `--user` must be a member of
    /// the group `sudo`. When a person is logged in on the device console, run
    /// `sudo transfer enable` there.
    Enable,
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
    /// List the installed applications.
    ///
    /// Each line has the name, the version, the repository and the SHA-256 of the
    /// archive. The values are `unknown` when the record of the application is damaged
    /// or has another format. The repository of a local archive is `-`.
    Applications,
    /// Install an application, or update it when the device has it.
    ///
    /// The device checks the archive with the files of its registry. The command also sets
    /// the clock of the device to the time of this computer. The device needs no network.
    InstallApplication {
        /// Package archive (`.xpk`).
        #[arg(value_name = "ARCHIVE")]
        archive: &'a str,
        /// Local directory with the layout of the registry. It has the files for this
        /// archive, each with its signature.
        #[arg(long, value_name = "DIRECTORY")]
        registry_files: &'a str,
        /// Repository of a new application, when the device has more than one.
        #[arg(long, value_name = "NAME")]
        repository: Option<&'a str>,
        /// Accept the services of the package. They run without a user.
        #[arg(long)]
        allow_services: bool,
    },
    /// Remove an installed application. The data of its users stays.
    RemoveApplication {
        /// Name of the package, for example `dev.xila.clock`.
        #[arg(value_name = "NAME")]
        name: &'a str,
    },
    /// End an interrupted installation, update or removal of an application.
    ///
    /// Each other change of the applications does this first.
    RecoverApplications,
    /// Show the settings of the device, or change them.
    ///
    /// Without an option, each line has the name of a setting and its value. The value is
    /// `-` when the device uses its default. The time zone has its name, or `-`, and then
    /// its rule. With options, the command changes these settings. The device uses them
    /// after `restart`.
    Settings {
        /// Name of the IANA database, for example `Europe/Paris`.
        #[arg(long, value_name = "NAME")]
        time_zone: Option<&'a str>,
        /// 1 to 3 time servers, with a comma between them.
        #[arg(long, value_name = "NAMES")]
        time_servers: Option<&'a str>,
        /// Name of the device on the local network, without `.local`.
        #[arg(long, value_name = "NAME")]
        host_name: Option<&'a str>,
    },
    /// Save the Wi-Fi network of the device. The device uses it after `restart`.
    ///
    /// The command asks for the password of the network. It replaces the saved network.
    Wifi {
        #[arg(value_name = "NETWORK")]
        network: &'a str,
        /// Read the password of the network from the first line of this file.
        #[arg(long, value_name = "FILE")]
        network_password_file: Option<&'a str>,
        /// The network has no password.
        #[arg(long)]
        open: bool,
    },
    /// Restart the device.
    Restart,
    /// Run an executable and display its output.
    ///
    /// The commands of the shell, for example `cat`, are not executables.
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
            given,
            source: permission_bits(&metadata),
        })
    }

    fn send(mut self, connection: &mut Connection, remote: &str) -> Result<(), Failure> {
        // The device keeps the bits of a file that it replaces when the
        // request has no mode.
        let mode = match self.given {
            Some(mode) => Some(mode),
            None => match self.source {
                Some(mode) if !is_file(connection, remote)? => Some(mode),
                _ => None,
            },
        };
        let mut content = Vec::new();
        self.input.read_to_end(&mut content)?;
        let size = content.len();
        match mode {
            Some(mode) => eprintln!("Uploading {size} bytes with mode {mode:03o}."),
            None => eprintln!("Uploading {size} bytes."),
        }
        connection.session.write(remote, content, mode)?;
        connection.wait(progress("Sent"))?;
        eprintln!("Uploaded and verified {size} bytes.");
        Ok(())
    }
}

enum PreparedCommand<'a> {
    Identify,
    /// `prepare_session` creates the account.
    CreateFirstAccount,
    Enable,
    Push(&'a str, Upload),
    PushDirectory(DirectoryContent),
    Pull(&'a str, &'a str, tempfile::NamedTempFile),
    List(&'a str),
    Metadata(&'a str),
    Remove(&'a str),
    Applications,
    InstallApplication(Installation),
    RemoveApplication(&'a str),
    RecoverApplications,
    Settings,
    ChangeSettings(Settings),
    /// `execute` gets the network, because it has a password.
    Wifi,
    Restart,
    Run(&'a str, Vec<&'a str>),
}

impl<'a> PreparedCommand<'a> {
    fn prepare(command: DeviceCommand<'a>) -> Result<Self> {
        Ok(match command {
            DeviceCommand::Identify => Self::Identify,
            DeviceCommand::CreateFirstAccount { .. } => Self::CreateFirstAccount,
            DeviceCommand::Enable => Self::Enable,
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
                    )
                    .into());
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
            DeviceCommand::Applications => Self::Applications,
            DeviceCommand::InstallApplication {
                archive,
                registry_files,
                repository,
                allow_services,
            } => Self::InstallApplication(read_installation(
                archive,
                registry_files,
                repository,
                allow_services,
                SystemTime::now(),
            )?),
            DeviceCommand::RemoveApplication { name } => Self::RemoveApplication(name),
            DeviceCommand::RecoverApplications => Self::RecoverApplications,
            DeviceCommand::Settings {
                time_zone: None,
                time_servers: None,
                host_name: None,
            } => Self::Settings,
            DeviceCommand::Settings {
                time_zone,
                time_servers,
                host_name,
            } => {
                let time_zone = time_zone.map(|name| {
                    TimeZone::from_name(name)
                        .ok_or_else(|| format!("{name:?} is not a name of the IANA database."))
                });
                Self::ChangeSettings(Settings {
                    time_zone: time_zone.transpose()?,
                    time_servers: time_servers
                        .map(|names| names.split(',').map(Into::into).collect()),
                    host_name: host_name.map(Into::into),
                })
            }
            DeviceCommand::Wifi { .. } => Self::Wifi,
            DeviceCommand::Restart => Self::Restart,
            DeviceCommand::Run {
                executable,
                arguments,
            } => Self::Run(executable, arguments),
        })
    }

    /// Whether the command accepts this state of the session. The device checks
    /// the rights of each request.
    fn check(&self, state: SessionState) -> Result<()> {
        Err(match (self, state) {
            (Self::Identify, _) | (Self::Enable, SessionState::Disabled) => return Ok(()),
            (Self::CreateFirstAccount, _) => {
                "The device already has an account. Sign in with `--user NAME`."
            }
            (_, SessionState::AccountRequired) => {
                "The device has no account. Create the first one with `create-first-account NAME`."
            }
            (_, SessionState::SignInRequired) => {
                "Nobody is logged in on the device. Sign in with `--user NAME`."
            }
            (_, SessionState::Disabled) => {
                "The device does not allow management sessions. Allow them with `enable`."
            }
            (_, SessionState::Unprivileged | SessionState::Privileged) => return Ok(()),
        }
        .into())
    }

    fn execute(
        self,
        connection: &mut Connection,
        network: Option<Wifi>,
        cancellation: Cancellation,
    ) -> Result<i32, Failure> {
        let mut output = io::stdout().lock();
        match self {
            Self::Identify => {
                connection.session.describe()?;
                if let Answer::Identity(identity) = connection.answer()? {
                    write_identity(&mut output, *identity, connection.session.status())?;
                }
            }
            Self::CreateFirstAccount => {}
            Self::Enable => {
                if connection.state() == Some(SessionState::Disabled) {
                    connection.session.enable()?;
                    connection.answer()?;
                }
                eprintln!("The device allows management sessions.");
            }
            Self::Push(remote, upload) => upload.send(connection, remote)?,
            Self::PushDirectory(content) => {
                for directory in &content.directories {
                    directory::create(connection, directory)?;
                }
                for (local, remote) in &content.files {
                    eprintln!("Copying to {remote}.");
                    Upload::open(local, None)?.send(connection, remote)?;
                }
            }
            Self::Pull(remote, local, mut file) => {
                eprintln!("Downloading {remote}.");
                connection.session.read(remote)?;
                let answer = connection.wait(progress("Received"))?;
                cancellation.check()?;
                if let Answer::Content(content) = answer {
                    file.write_all(&content)?;
                    file.persist_noclobber(local).map_err(|error| error.error)?;
                    eprintln!("Downloaded and verified {} bytes.", content.len());
                }
            }
            Self::List(remote) => {
                connection.session.list(remote)?;
                if let Answer::Entries(entries) = connection.answer()? {
                    for entry in entries {
                        let statistics = entry.statistics;
                        writeln!(
                            output,
                            "{:?}\t{}\t{:?}",
                            statistics.kind, statistics.size, entry.name
                        )?;
                    }
                }
            }
            Self::Metadata(remote) => {
                connection.session.statistics(remote)?;
                if let Answer::Statistics(statistics) = connection.answer()? {
                    writeln!(output, "{:?}\t{}", statistics.kind, statistics.size)?;
                }
            }
            Self::Remove(remote) => {
                connection.session.remove(remote)?;
                connection.answer()?;
            }
            Self::Applications => {
                let applications = connection.perform(management::applications())?;
                if applications.is_empty() {
                    eprintln!("No application is installed.");
                }
                for application in applications {
                    let (version, repository, digest) = match &application.origin {
                        Some(origin) => (
                            &*origin.version,
                            origin.repository.as_deref().unwrap_or("-"),
                            &*origin.archive_sha256,
                        ),
                        None => ("unknown", "unknown", "unknown"),
                    };
                    writeln!(
                        output,
                        "{}\t{version}\t{repository}\t{digest}",
                        application.name
                    )?;
                }
            }
            Self::InstallApplication(installation) => {
                let installed =
                    connection.change(management::install(installation), show_step())?;
                let application = installed.application;
                let version = application.origin.map(|origin| origin.version);
                show(
                    installed.report,
                    &format!(
                        "Installed {} {}.",
                        application.name,
                        version.unwrap_or_default()
                    ),
                );
            }
            Self::RemoveApplication(name) => {
                let report = connection.change(management::remove(name), |_, _| ())?;
                show(report, &format!("Removed {name}."));
            }
            Self::RecoverApplications => {
                let report = connection.change(management::recover(), |_, _| ())?;
                show(
                    report,
                    "No operation on the applications is interrupted now.",
                );
            }
            Self::Settings => {
                let settings = connection.perform(management::settings())?;
                let time_zone = settings.time_zone.map(|zone| {
                    let name = zone.name.unwrap_or("-".into());
                    format!("{name}\t{}", zone.rule)
                });
                for (name, value) in [
                    ("time zone", time_zone),
                    (
                        "time servers",
                        settings.time_servers.map(|names| names.join(",")),
                    ),
                    ("host name", settings.host_name),
                ] {
                    writeln!(output, "{name}\t{}", value.as_deref().unwrap_or("-"))?;
                }
            }
            Self::ChangeSettings(settings) => {
                if connection.perform(management::change_settings(settings))? {
                    eprintln!("The device uses the new settings after `restart`.");
                } else {
                    eprintln!(
                        "The device already has these settings. It uses them after `restart`."
                    );
                }
            }
            Self::Wifi => {
                let network = network.expect("`read_network` gives the network of `wifi`");
                connection.perform(management::set_wifi(network))?;
                eprintln!("The device uses the network after `restart`.");
            }
            Self::Restart => {
                match connection.perform(management::restart()) {
                    // The firmware makes the USB port of some boards, so the port goes away.
                    Err(Failure::Local(error)) if error.kind() == io::ErrorKind::BrokenPipe => {
                        connection.session.interrupt();
                    }
                    result => result?,
                }
                eprintln!(
                    "The device did not refuse the restart. Open a session again to check it."
                );
            }
            Self::Run(executable, arguments) => {
                let (status, is_complete) = connection.run(executable, &arguments, &mut output)?;
                if !is_complete {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("The output is not complete: a part of it is damaged or lost. The program ended with status {status}."),
                    )
                    .into());
                }
                return Ok(status);
            }
        }
        Ok(0)
    }
}

/// Read the files of an installation. The device checks them.
fn read_installation(
    archive: &str,
    registry_files: &str,
    repository: Option<&str>,
    allow_services: bool,
    now: SystemTime,
) -> Result<Installation> {
    const ROOT: &str = "/registry";
    let registry = DirectoryContent::read(Path::new(registry_files), ROOT)?;
    let registry_files = registry
        .files
        .into_iter()
        .map(|(local, remote)| Ok((remote[ROOT.len() + 1..].into(), fs::read(local)?)))
        .collect::<io::Result<_>>()?;
    // The installation refuses 0, for a clock before 1970.
    let time = now
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default();
    Ok(Installation {
        archive: fs::read(archive)?,
        registry_files,
        repository: repository.map(Into::into),
        time: time.as_secs().try_into()?,
        allow_services,
    })
}

/// Show the steps of an installation to a person.
fn show_step() -> impl FnMut(Step, u64) {
    let mut next = 1;
    let mut last = None;
    move |step, bytes| {
        if let Step::Send { sent: files, total } = step {
            let sent = files + bytes;
            if sent >= next {
                eprintln!("Sent {sent} of {total} bytes.");
                next = sent.saturating_add(PROGRESS);
            }
        } else if last != Some(step) {
            last = Some(step);
            match step {
                Step::Prepare => eprintln!("Preparing the device."),
                Step::Install => {
                    eprintln!("The device checks and installs the archive. This can take minutes.");
                }
                Step::Send { .. } | Step::Finish => {}
            }
        }
    }
}

/// Show the text of a change that succeeded, or `other` when the device wrote nothing.
fn show(report: Report, other: &str) {
    if report.text.is_empty() && report.is_complete {
        eprintln!("{other}");
    } else {
        eprintln!("{}", Printable(report));
    }
}

/// Write one line for each value that the device gives.
fn write_identity(
    output: &mut impl Write,
    identity: Identity,
    status: Option<Status>,
) -> io::Result<()> {
    let size = |size: Option<u64>| size.map(|size| size.to_string());
    let state = status.map(|status| {
        match status.state {
            SessionState::AccountRequired => "no account exists",
            SessionState::SignInRequired => "nobody is logged in",
            SessionState::Disabled => "management sessions are not allowed",
            SessionState::Unprivileged => "read only",
            SessionState::Privileged => "all rights",
        }
        .into()
    });
    for (name, value) in [
        ("board", identity.board),
        ("version", identity.version),
        ("commit", identity.commit),
        ("build date", identity.build_date),
        ("target", identity.target),
        ("flash layout", identity.flash_layout),
        ("locale", identity.locale),
        (
            "storage format",
            identity.storage_format.map(|format| format.to_string()),
        ),
        ("storage size", size(identity.storage_size)),
        ("storage free", size(identity.storage_free)),
        ("user", identity.user_name),
        ("session", state),
    ] {
        if let Some(value) = value {
            writeln!(output, "{name}\t{value}")?;
        }
    }
    Ok(())
}

/// Whether `remote` is a file on the device. The session stays usable when
/// nothing has this path.
fn is_file(connection: &mut Connection, remote: &str) -> Result<bool, Failure> {
    Ok(connection
        .find(remote)?
        .is_some_and(|statistics| statistics.kind == EntryKind::File))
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

/// Read a password from `file`, or from the terminal without an echo. `option` selects
/// the file, and `owner` is the account or the network. `is_new` asks two times.
fn read_password(owner: &str, file: Option<&str>, option: &str, is_new: bool) -> Result<Password> {
    let password = if let Some(path) = file {
        read_password_file(path)
            .map_err(|error| format!("Cannot read the password file {path}: {error}"))?
    } else {
        let ask = |text: String| match rpassword::prompt_password(text) {
            Ok(password) => Ok(Password::from(password)),
            Err(error) => Err(format!(
                "Cannot read the password from the terminal: {error}. Without a terminal, use `{option}`."
            )),
        };
        let password = ask(format!("Password of {owner}: "))?;
        if is_new && ask(format!("Password of {owner} again: "))? != password {
            return Err("The two passwords are different.".into());
        }
        password
    };
    if password.is_empty() {
        return Err("The password is empty.".into());
    }
    Ok(password)
}

/// The network of the command `wifi`.
fn read_network(command: &DeviceCommand<'_>) -> Result<Option<Wifi>> {
    let &DeviceCommand::Wifi {
        network,
        network_password_file: file,
        open,
    } = command
    else {
        return Ok(None);
    };
    if open && file.is_some() {
        return Err("`--open` and `--network-password-file` exclude each other.".into());
    }
    let password = if open {
        None
    } else {
        let owner = format!("the network {network:?}");
        Some(read_password(
            &owner,
            file,
            "--network-password-file",
            false,
        )?)
    };
    Ok(Some(Wifi {
        name: network.into(),
        password,
    }))
}

fn read_password_file(path: &str) -> io::Result<Password> {
    let mut file = File::open(path)?;
    #[cfg(unix)]
    if permission_bits(&file.metadata()?).is_some_and(|bits| bits & 0o044 != 0) {
        eprintln!("Warning: other users of this computer can read the password file {path}.");
    }
    let mut content = String::new();
    let result = file.read_to_string(&mut content);
    // Overwrites the content after an error too.
    let mut password = Password::from(content);
    result?;
    password.keep_first_line();
    Ok(password)
}

/// Create the first account or sign in when the user asks for it, and check that
/// the command can run.
fn prepare_session(
    connection: &mut Connection,
    command: &PreparedCommand<'_>,
    credentials: Option<(&str, Password)>,
) -> Result<()> {
    let creates_account = matches!(command, PreparedCommand::CreateFirstAccount);
    match (connection.state(), credentials) {
        (Some(SessionState::AccountRequired), Some((user, password))) if creates_account => {
            connection.session.create_first_account(user, password)?;
            connection.answer()?;
            eprintln!("Created the account {user}.");
            return Ok(());
        }
        (Some(SessionState::SignInRequired), Some((user, password))) if !creates_account => {
            connection.session.authenticate(user, password)?;
            connection.answer()?;
        }
        (state, Some(_)) if !creates_account && state != Some(SessionState::AccountRequired) => {
            return Err(
                "A person is logged in on the device console. Log out there, or omit `--user`."
                    .into(),
            );
        }
        // `check` gives the reason when the command cannot run.
        _ => {}
    }
    connection
        .state()
        .map_or(Ok(()), |state| command.check(state))
}

pub fn execute(arguments: DeviceCommandLine<'_>) -> Result<()> {
    if arguments.timeout == 0 || arguments.baud_rate == 0 {
        return Err("The baud rate and timeout must be greater than zero.".into());
    }
    let new_user = match arguments.command {
        DeviceCommand::CreateFirstAccount { name } => Some(name),
        _ => None,
    };
    if new_user.is_some() && arguments.user.is_some() {
        return Err("`create-first-account` signs in with the new account. Omit `--user`.".into());
    }
    let user = new_user.or(arguments.user);
    if user.is_none() && arguments.password_file.is_some() {
        return Err("`--password-file` needs `--user`.".into());
    }
    let cancellation = Cancellation::listen()?;
    // Not a part of `command`, as the credentials.
    let network = read_network(&arguments.command)?;
    let command = PreparedCommand::prepare(arguments.command)?;
    // Not a part of `command`: the command writes its values to the terminal.
    let credentials = match user {
        Some(user) => {
            let password = read_password(
                &format!("{user} on the device"),
                arguments.password_file,
                "--password-file",
                new_user.is_some(),
            )?;
            Some((user, password))
        }
        None => None,
    };
    let port = Port::open(arguments.port, arguments.baud_rate, cancellation)
        .map_err(|error| format!("Cannot open {}: {error}", arguments.port))?;
    let frame_limit = if arguments.pseudo_terminal {
        FrameLimit::Long
    } else {
        FrameLimit::Short
    };
    let timeout = Duration::from_secs(u64::from(arguments.timeout));
    let mut connection = Connection::new(port, frame_limit, timeout);
    let result = open(&mut connection, arguments.port).and_then(|()| {
        prepare_session(&mut connection, &command, credentials)?;
        let status = command.execute(&mut connection, network, cancellation)?;
        cancellation.check()?;
        connection.end()?;
        Ok(status)
    });
    match result {
        Ok(0) => Ok(()),
        Ok(status) => Err(format!("The device executable exited with status {status}.").into()),
        Err(error) => {
            connection.interrupt();
            Err(error)
        }
    }
}

fn open(connection: &mut Connection, port: &str) -> Result<()> {
    connection.session.open()?;
    match connection.answer() {
        Ok(_) => Ok(()),
        Err(Failure::Session(console::Error::NoAnswer)) => Err(format!(
            "No answer on {port}. Check the port. The firmware must have console management with protocol version 5. A device with another program on its console does not answer."
        )
        .into()),
        Err(error) => Err(format!("Cannot start a session on {port}: {error}").into()),
    }
}

/// Bytes between two lines about the progress.
const PROGRESS: u64 = 64 * 1024;

fn progress(action: &str) -> impl FnMut(u64) {
    let mut next = 1;
    move |bytes| {
        if bytes >= next {
            eprintln!("{action} {bytes} bytes.");
            next = bytes.saturating_add(PROGRESS);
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

    #[test]
    fn an_installation_needs_a_correct_clock() {
        let directory = tempfile::tempdir().unwrap();
        let archive = directory.path().join("archive");
        fs::write(&archive, b"Archive").unwrap();
        let archive = archive.to_str().unwrap();
        let registry = directory.path().to_str().unwrap();
        let day = Duration::from_secs(24 * 60 * 60);
        let epoch = SystemTime::UNIX_EPOCH;
        for (now, end) in [
            (epoch - day, "Set it, then try again."),
            (epoch + day, "Set it, then try again."),
            // The next check: the directory has no entry.
            (epoch + 21_000 * day, "or update this tool."),
        ] {
            let installation = read_installation(archive, registry, None, false, now).unwrap();
            let mut session = console::Session::new(console::Options::default());
            let result = management::install(installation).start(&mut session);
            let text = result.unwrap().unwrap_err().to_string();
            assert!(text.ends_with(end), "{text}");
        }
    }

    #[test]
    fn an_incomplete_installation_names_the_command_that_ends_it() {
        let error = Failure::Management(management::Error::Incomplete(Report {
            text: "Text".into(),
            is_complete: true,
        }));
        let text = "The device says: Text\nUse `recover-applications`.";
        assert!(error.to_string().ends_with(text));
    }
}
