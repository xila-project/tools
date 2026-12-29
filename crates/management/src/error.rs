use alloc::string::String;
use core::fmt;

/// Why a procedure failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// The name is not the name of a package.
    InvalidName,
    /// A request of the session failed. The device changed nothing.
    Session(console::Error),
    /// The device started a change and did not give its result. The change can be complete,
    /// partial or not started. Read [`applications`](crate::applications) again, and use
    /// [`recover`](crate::recover).
    NoResult(console::Error),
    /// The firmware does not have the command `package`.
    NotSupported,
    /// The command `package` refused the operation.
    Package { problem: Problem, report: Report },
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
                "The registry files are too old or not complete, or the clock of the device is not correct."
            }
            Self::NotTrusted => "The package is damaged, withdrawn or not trusted. Do not install it.",
            Self::Incompatible => "The package is not for this device or its firmware.",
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
            Self::NotSupported => {
                formatter.write_str("The firmware does not have the command `package`.")
            }
            Self::Package { problem, report } => {
                problem.fmt(formatter)?;
                if !report.text.is_empty() || !report.is_complete {
                    write!(formatter, " The device says: {report}")?;
                }
                Ok(())
            }
        }
    }
}

impl core::error::Error for Error {}
