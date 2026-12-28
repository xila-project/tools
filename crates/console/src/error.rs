use alloc::string::String;
use core::fmt;

use console_protocol::FailureCode;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// Another request waits for its answer.
    Busy,
    /// The session is not open.
    Closed,
    /// The status of the session does not permit the request.
    NotPermitted,
    /// A path, a mode or an argument is not valid.
    InvalidArgument,
    /// No device accepts this password for a new account.
    InvalidPassword,
    /// The request does not fit in a frame.
    TooLong,
    /// The user name and the password do not fit in a frame.
    CredentialsTooLong,
    /// The board refused the request.
    Refused { code: FailureCode, text: String },
    /// Each answer arrived with an error.
    Damaged,
    /// The board sent nothing for the time limit.
    NoAnswer,
    /// A file or an answer is larger than [`Options::maximum_size`](crate::Options).
    TooLarge,
    /// The firmware does not have the service of the request.
    Unsupported,
    /// The firmware has an older version of the protocol.
    DeviceOlder,
    /// The firmware has a newer version of the protocol.
    HostOlder,
    /// The shell did not start the responder. The text is its last line.
    NotAvailable(String),
    /// The answer does not belong to the request.
    Protocol,
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Busy => "Another request is in progress.",
            Self::Closed => "The session is closed.",
            Self::NotPermitted => "The session does not permit this request.",
            Self::InvalidArgument => "A path, a mode or an argument is not valid.",
            Self::InvalidPassword => {
                "A new password has 1 to 256 bytes and no control character, and does not start with `~XC`."
            }
            Self::TooLong => {
                "The request exceeds the frame limit. Use a shorter device path or fewer arguments."
            }
            Self::CredentialsTooLong => {
                "The user name and the password are too long for this connection. Log in on the device console."
            }
            Self::Refused { code, text } => {
                return match code {
                    FailureCode::AuthenticationFailed => formatter.write_str(text),
                    FailureCode::PermissionDenied => {
                        write!(formatter, "Permission denied: {text}")
                    }
                    _ => write!(formatter, "{code:?}: {text}"),
                };
            }
            Self::Damaged => "The data arrived with an error each time. Try another cable or port.",
            Self::NoAnswer => "The device did not send a response.",
            Self::TooLarge => "The file is larger than the limit of this session.",
            Self::Unsupported => "The firmware of the device does not have this service.",
            Self::DeviceOlder => {
                "The device uses an older version of the console protocol. Update its firmware."
            }
            Self::HostOlder => {
                "The device uses a newer version of the console protocol. Update this tool."
            }
            Self::NotAvailable(text) => text,
            Self::Protocol => "The device sent an answer that does not belong to the request.",
        })
    }
}

impl core::error::Error for Error {}
