use alloc::string::String;
use core::fmt;

/// Why a procedure failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// The name is not the name of a package.
    InvalidName,
    /// A request of the session failed.
    Session(console::Error),
    /// The firmware does not have the command `package`.
    NotSupported,
    /// The command `package` refused the operation. The text comes from the device, and
    /// can be empty.
    Package { problem: Problem, text: String },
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
            Self::Other => "The device refused the operation.",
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
            Self::NotSupported => {
                formatter.write_str("The firmware does not have the command `package`.")
            }
            Self::Package { problem, text } => {
                problem.fmt(formatter)?;
                if !text.is_empty() {
                    write!(formatter, " The device says: {text}")?;
                }
                Ok(())
            }
        }
    }
}

impl core::error::Error for Error {}
