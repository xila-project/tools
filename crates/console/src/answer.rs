use alloc::{boxed::Box, string::String, vec::Vec};

use console_protocol::{EntryKind, Services, SessionState, debugging::Screenshot, property};

use crate::Error;

/// What the board permits now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Status {
    pub state: SessionState,
    pub services: Services,
}

/// The board and its firmware. A value is [`None`] when the board does not give it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Identity {
    pub board: Option<String>,
    pub version: Option<String>,
    pub commit: Option<String>,
    /// `YYYY-MM-DD` in UTC.
    pub build_date: Option<String>,
    /// Rust target.
    pub target: Option<String>,
    /// Algorithm, a colon and the digest.
    pub flash_layout: Option<String>,
    pub locale: Option<String>,
    /// Number that identifies the storage formats of the firmware. It says nothing
    /// about the content of the storage. [`None`] is unknown, and not compatible.
    pub storage_format: Option<u16>,
    /// Size of the system volume in bytes. Only after the sign-in.
    pub storage_size: Option<u64>,
    /// Free space of the system volume in bytes. Only after the sign-in.
    pub storage_free: Option<u64>,
    /// User of the session. Only after the sign-in. A member of the group `sudo` who
    /// signed in with [`Session::authenticate`](crate::Session::authenticate) has a
    /// session of `root`.
    pub user_name: Option<String>,
}

impl Identity {
    pub(crate) fn set(&mut self, identifier: u8, value: &str) {
        let text = match identifier {
            property::BOARD => &mut self.board,
            property::VERSION => &mut self.version,
            property::COMMIT => &mut self.commit,
            property::BUILD_DATE => &mut self.build_date,
            property::TARGET => &mut self.target,
            property::FLASH_LAYOUT => &mut self.flash_layout,
            property::LOCALE => &mut self.locale,
            property::USER_NAME => &mut self.user_name,
            property::STORAGE_FORMAT => return self.storage_format = value.parse().ok(),
            property::STORAGE_SIZE => return self.storage_size = value.parse().ok(),
            property::STORAGE_FREE => return self.storage_free = value.parse().ok(),
            // A newer board can have more properties.
            _ => return,
        };
        *text = Some(value.into());
    }
}

/// Type and size of a path on the board.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileStatistics {
    pub kind: EntryKind,
    pub size: u64,
}

/// One entry of a directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub statistics: FileStatistics,
}

/// The result of a request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    /// Of `open`, `authenticate`, `create_first_account` and `enable`.
    Status(Status),
    Identity(Box<Identity>),
    Statistics(FileStatistics),
    Entries(Vec<Entry>),
    /// A complete file. Its digest is correct.
    Content(Vec<u8>),
    /// The pixels have the size of the screenshot.
    Screenshot(Screenshot, Vec<u8>),
    /// A program ended.
    Exited {
        status: i32,
        /// False when the device sent another number of bytes than the session
        /// received: a frame of the output is damaged or lost.
        is_output_complete: bool,
    },
    /// Of `write` and `remove`.
    Done,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// The request ended well.
    Completed(Answer),
    /// The request failed. The session accepts the next one.
    Failed(Error),
    /// Complete bytes of the present file. The count starts again when the
    /// session repeats a damaged transfer.
    Progress(u64),
    /// The status changed without a request, for example after a restart.
    Status(Status),
    /// Output and error output of the program that `run` started.
    Output(Vec<u8>),
    /// Console text that is not a frame, for example a log line.
    Text(Vec<u8>),
    /// The session is over, and its request too. There is no error after `end`
    /// and `interrupt`. `open` starts a new session.
    Closed(Option<Error>),
}
