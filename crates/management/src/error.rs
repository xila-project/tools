use alloc::string::String;
use core::fmt;

use crate::Setting;

/// Why a procedure failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// The name is not the name of a package.
    InvalidName,
    /// This name is not the name of a repository.
    InvalidRepository(String),
    /// The name of this file in the directory for installations is not permitted.
    InvalidEntry(String),
    /// The time of an installation is before 2026 or after 9999.
    InvalidTime,
    /// No registry file is the entry of the archive.
    NoEntry,
    /// The registry files have entries of two applications for the archive.
    SeveralEntries,
    /// The record of the installed application is damaged, or has a format that this
    /// crate does not know. The device refuses an update of a damaged one.
    UnknownOrigin,
    /// The installed application comes from a local archive. The device refuses its update
    /// from a repository.
    LocalOrigin,
    /// The installed application comes from this other repository.
    OtherRepository(String),
    /// A request of the session failed. The applications did not change.
    Session(console::Error),
    /// The device started a change and did not give its result. The change can be complete,
    /// partial or not started. Read [`applications`](crate::applications) again, and use
    /// [`recover`](crate::recover).
    NoResult(console::Error),
    /// The firmware does not have this program.
    NotSupported(&'static str),
    /// The command `package` refused the operation.
    Package { problem: Problem, report: Report },
    /// The device cannot set its clock, make the directories of an installation, or remove
    /// the file of an interrupted transfer. The applications and the present setting did not
    /// change.
    Preparation(Report),
    /// The device did not store a file, and gave this text. Its storage can be full. The
    /// applications did not change.
    NotStored(Report),
    /// The application is in place, but `package` reported an error after this, for example
    /// for a service. Use [`recover`](crate::recover) and read its text.
    Incomplete(Report),
    /// The device cannot use this value. The procedure sent nothing, or the file of the
    /// setting has other fields that leave no space for the value.
    InvalidSetting(Setting),
    /// The device refused to restart.
    NotRestarted(Report),
    /// `package` succeeded, but the device has another archive of the application, or none.
    /// Another session changed it.
    OtherArchive,
}

/// What the command `package` wrote.
///
/// The text comes from the device, is for a person, and can be empty. It can have control
/// characters: show it as text, and never as markup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    pub text: String,
    /// False when a part of the text is damaged, lost, or too long to keep.
    pub is_complete: bool,
}

impl Report {
    fn quote(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_complete && self.text.is_empty() {
            return Ok(());
        }
        write!(formatter, " The device says: {self}")
    }
}

impl fmt::Display for Report {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.text)?;
        match (self.is_complete, self.text.is_empty()) {
            (true, _) => Ok(()),
            (false, true) => formatter.write_str("(The text is missing.)"),
            (false, false) => formatter.write_str(" (A part of the text is missing.)"),
        }
    }
}

/// The reason of the command `package`, from its exit status.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Problem {
    /// A problem without its own number. Its text has the reason.
    Other,
    /// Remove an application.
    StorageFull,
    /// Another operation runs, or the recovery of an interrupted one failed. Try again,
    /// then use [`recover`](crate::recover) and read its text.
    Busy,
    /// The registry files are too old or not complete, or the clock of the device has no
    /// time. Set the clock and get the files again.
    Expired,
    /// A signature, a key or a digest is not correct, the archive is damaged, or the
    /// registry withdrew the version. Do not install the package.
    NotTrusted,
    /// The package is not for this device or its firmware. Another version of the
    /// package or an update of the firmware can help.
    Incompatible,
    /// The package has services that the person must accept.
    ConsentNeeded,
}

impl Problem {
    /// The number of a problem does not change. A newer device can have more numbers.
    pub(crate) fn new(status: i32) -> Self {
        match status {
            2 => Self::StorageFull,
            3 => Self::Busy,
            4 => Self::Expired,
            5 => Self::NotTrusted,
            6 => Self::Incompatible,
            7 => Self::ConsentNeeded,
            _ => Self::Other,
        }
    }
}

impl From<console::Error> for Error {
    fn from(error: console::Error) -> Self {
        Self::Session(error)
    }
}

impl fmt::Display for Problem {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Other => "The operation failed.",
            Self::StorageFull => "The storage of the device is full. Remove an application.",
            Self::Busy => "Another package operation did not end. Try again.",
            Self::Expired => {
                "The registry files are too old or not complete, or the clock of the device is not correct. Get the registry files again."
            }
            Self::NotTrusted => "The package is damaged, withdrawn or not trusted. Do not install it.",
            Self::Incompatible => {
                "The package is not for this device or its firmware. Select another version, or update the firmware."
            }
            Self::ConsentNeeded => "The package has services that you must accept.",
        })
    }
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidName => formatter.write_str(
                "The name of a package has parts with a point between them, for example `dev.xila.clock`.",
            ),
            Self::Session(error) => error.fmt(formatter),
            Self::NoResult(error) => write!(
                formatter,
                "{error} The operation can be complete, partial or not started."
            ),
            Self::InvalidRepository(name) => {
                write!(formatter, "{name:?} is not the name of a repository.")
            }
            Self::InvalidEntry(path) => write!(
                formatter,
                "The device has the file {path:?}. Its name is not permitted there. Remove the file."
            ),
            Self::InvalidTime => formatter
                .write_str("The clock of this computer is not correct. Set it, then try again."),
            Self::NoEntry => formatter.write_str(
                "The registry files have no entry for this archive. Get the archive and the files again, or update this tool.",
            ),
            Self::SeveralEntries => formatter.write_str(
                "The registry files have more than one application for this archive.",
            ),
            Self::UnknownOrigin => formatter.write_str(
                "This tool cannot read the record of the installed application. Update this tool. If the record is damaged, remove the application and install it again. The data of its users stays.",
            ),
            Self::LocalOrigin => formatter.write_str(
                "The installed application comes from a local archive. Remove it and install it again. The data of its users stays.",
            ),
            Self::OtherRepository(name) => write!(
                formatter,
                "The installed application comes from the repository {name:?}. Select this repository, or remove the application and install it again."
            ),
            Self::NotSupported(program) => {
                write!(formatter, "The firmware does not have the command `{program}`.")
            }
            Self::Preparation(report) => {
                formatter.write_str("The device cannot prepare the change.")?;
                report.quote(formatter)
            }
            Self::NotStored(report) => {
                formatter.write_str(
                    "The device did not store a file. If its storage is full, remove an application.",
                )?;
                report.quote(formatter)
            }
            Self::Incomplete(report) => {
                formatter.write_str(
                    "The application is installed, but its installation is not complete.",
                )?;
                report.quote(formatter)
            }
            Self::InvalidSetting(setting) => setting.fmt(formatter),
            Self::NotRestarted(report) => {
                formatter.write_str("The device did not restart.")?;
                report.quote(formatter)
            }
            Self::OtherArchive => {
                formatter.write_str("The device does not have this archive now. Try again.")
            }
            Self::Package { problem, report } => {
                problem.fmt(formatter)?;
                report.quote(formatter)
            }
        }
    }
}

impl core::error::Error for Error {}
