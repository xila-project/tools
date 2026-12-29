use alloc::{boxed::Box, string::String, vec::Vec};
use core::time::Duration;

use console_protocol::{
    HashAlgorithm, MAXIMUM_DATA, Message, SessionState, VERSION,
    debugging::{Request, Response},
    erase,
};
use sha2::{Digest, Sha256};

use crate::{Answer, Entry, Error, FileStatistics, Identity, Screenshot, Status};

/// A password. Its memory is overwritten at the end of its use.
#[derive(PartialEq, Eq)]
pub struct Password(String);

impl Password {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The text, for the content of a file. Do not copy it to a `String`: only this type and
    /// the session overwrite their memory.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub(crate) fn is_valid_for_new_account(&self) -> bool {
        console_protocol::Password(&self.0).is_valid_for_new_account()
    }

    /// Keep the text before the first line break, and overwrite the rest.
    pub fn keep_first_line(&mut self) {
        let end = self.0.find(['\r', '\n']).unwrap_or(self.0.len());
        let mut bytes = core::mem::take(&mut self.0).into_bytes();
        erase(&mut bytes[end..]);
        bytes.truncate(end);
        // The line break is one byte, so the text stays valid.
        self.0 = String::from_utf8(bytes).unwrap_or_default();
    }
}

impl From<String> for Password {
    fn from(password: String) -> Self {
        Self(password)
    }
}

impl Drop for Password {
    fn drop(&mut self) {
        erase(&mut core::mem::take(&mut self.0).into_bytes());
    }
}

/// The content of a file to write. Its memory is overwritten at the end of its use,
/// because a file can have a password.
pub(crate) struct Content(Vec<u8>);

impl From<Vec<u8>> for Content {
    fn from(content: Vec<u8>) -> Self {
        Self(content)
    }
}

impl core::ops::Deref for Content {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        &self.0
    }
}

impl Drop for Content {
    fn drop(&mut self) {
        erase(&mut self.0);
    }
}

#[derive(PartialEq, Eq)]
pub(crate) enum WriteStage {
    Begin,
    Data,
    End,
}

/// A request and what is known of its answer.
pub(crate) enum Operation {
    Open,
    /// Keeps the session open, and shows a change of the status.
    KeepOpen,
    /// `Hello`, then the credentials. `Hello` shows that the responder reads
    /// the console, and not a prompt that sends the password back.
    SignIn {
        creates_account: bool,
        user_name: String,
        password: Password,
        greeted: bool,
    },
    Enable,
    Describe(Identity),
    Statistics {
        path: String,
    },
    List {
        path: String,
        entries: Vec<Entry>,
        /// Memory of the entries, in bytes.
        size: u64,
    },
    /// `Statistics`, then `Read`. A path to a very large file thus fails at once.
    Read {
        path: String,
        content: Vec<u8>,
        measured: bool,
    },
    Write {
        path: String,
        mode: Option<u16>,
        content: Content,
        written: usize,
        /// Largest number of bytes in one frame.
        block: usize,
        stage: WriteStage,
    },
    Remove {
        path: String,
    },
    Run {
        path: String,
        arguments: String,
        started: bool,
        /// Number of received output bytes. It wraps, as the number of the device.
        output_size: u32,
        /// Longest time without output of the program.
        silence: Option<Duration>,
    },
    Screenshot {
        screenshot: Option<Screenshot>,
        pixels: Vec<u8>,
    },
    End,
}

/// What follows a frame of the answer.
pub(crate) enum Step {
    /// The answer has more frames.
    Wait,
    /// More bytes of a file arrived.
    Progress(u64),
    /// Output of a program.
    Output(Vec<u8>),
    /// Send the next message. A write gives its complete bytes.
    Next(Option<u64>),
    Complete(Answer),
    /// The request failed, and its answer is complete.
    Fail(Error),
    /// The answer is not complete, or not valid: the session cannot continue.
    Abort(Error),
    /// The complete answer has an error.
    Damaged,
    /// The board ended the session.
    Ended,
}

pub(crate) const HELLO: Message<'static> = Message::Hello {
    minimum_version: VERSION,
    maximum_version: VERSION,
};

impl Operation {
    /// The message that waits for an answer.
    pub(crate) fn message(&self) -> Message<'_> {
        match self {
            Self::SignIn { greeted: false, .. } => HELLO,
            _ => self.largest_message(),
        }
    }

    /// The largest message of the operation that is not `WriteData`.
    pub(crate) fn largest_message(&self) -> Message<'_> {
        match self {
            Self::Open | Self::KeepOpen => HELLO,
            Self::SignIn {
                creates_account,
                user_name,
                password,
                ..
            } => {
                let password = console_protocol::Password(&password.0);
                if *creates_account {
                    Message::CreateFirstAccount {
                        user_name,
                        password,
                    }
                } else {
                    Message::Authenticate {
                        user_name,
                        password,
                    }
                }
            }
            Self::Enable => Message::Enable,
            Self::Describe(_) => Message::Describe,
            Self::Statistics { path } => Message::Statistics { path },
            Self::List { path, .. } => Message::List { path },
            Self::Read {
                path,
                measured: false,
                ..
            } => Message::Statistics { path },
            Self::Read { path, .. } => Message::Read { path },
            Self::Write {
                path,
                mode,
                content,
                stage: WriteStage::Begin,
                ..
            } => Message::WriteBegin {
                path,
                size: content.len() as u64,
                mode: *mode,
            },
            Self::Write {
                content,
                written,
                block,
                stage: WriteStage::Data,
                ..
            } => Message::WriteData {
                data: next_block(content, *written, *block),
            },
            Self::Write { content, .. } => Message::WriteEnd {
                algorithm: HashAlgorithm::Sha256,
                digest: Sha256::digest(&**content).into(),
            },
            Self::Remove { path } => Message::Remove { path },
            Self::Run {
                path, arguments, ..
            } => Message::Run { path, arguments },
            Self::Screenshot { .. } => Message::DebugRequest(Request::Screenshot),
            Self::End => Message::End,
        }
    }

    /// Whether the answer has more than one frame. A repeat of the request then
    /// needs a new number, because the board sends only the last frame again.
    pub(crate) fn has_long_answer(&self) -> bool {
        matches!(
            self,
            Self::Describe(_)
                | Self::List { .. }
                | Self::Read { measured: true, .. }
                | Self::Screenshot { .. }
        )
    }

    /// Forget the frames of a long answer. Return whether the answer is a long one.
    pub(crate) fn restart(&mut self) -> bool {
        match self {
            Self::Describe(identity) => *identity = Identity::default(),
            Self::List { entries, size, .. } => {
                entries.clear();
                *size = 0;
            }
            Self::Read {
                content,
                measured: true,
                ..
            } => content.clear(),
            Self::Screenshot { screenshot, pixels } => {
                *screenshot = None;
                pixels.clear();
            }
            _ => return false,
        }
        true
    }

    /// Use one frame of the answer that is not a failure. `status` is the one of
    /// a `Welcome`. `maximum_size` limits the bytes of the complete answer.
    pub(crate) fn accept(
        &mut self,
        message: Message<'_>,
        status: Option<Status>,
        maximum_size: u64,
    ) -> Step {
        match (self, message) {
            (
                Self::SignIn {
                    creates_account,
                    greeted: greeted @ false,
                    ..
                },
                Message::Welcome { state, .. },
            ) => {
                let expected = if *creates_account {
                    SessionState::AccountRequired
                } else {
                    SessionState::SignInRequired
                };
                if state != expected {
                    return Step::Fail(Error::NotPermitted);
                }
                *greeted = true;
                Step::Next(None)
            }
            (
                Self::Open | Self::KeepOpen | Self::SignIn { .. } | Self::Enable,
                Message::Welcome { .. },
            ) => status.map_or(Step::Abort(Error::Protocol), |status| {
                Step::Complete(Answer::Status(status))
            }),
            (Self::Describe(identity), Message::Property { identifier, value }) => {
                identity.set(identifier, value);
                Step::Wait
            }
            (Self::Describe(identity), Message::Done) => {
                Step::Complete(Answer::Identity(Box::new(core::mem::take(identity))))
            }
            (Self::Statistics { .. }, Message::FileStatistics { kind, size }) => {
                Step::Complete(Answer::Statistics(FileStatistics { kind, size }))
            }
            (
                Self::List {
                    entries,
                    size: total,
                    ..
                },
                Message::Entry { kind, size, name },
            ) => {
                *total += (size_of::<Entry>() + name.len()) as u64;
                if *total > maximum_size {
                    return Step::Abort(Error::TooLarge);
                }
                entries.push(Entry {
                    name: name.into(),
                    statistics: FileStatistics { kind, size },
                });
                Step::Wait
            }
            (Self::List { entries, .. }, Message::Done) => {
                Step::Complete(Answer::Entries(core::mem::take(entries)))
            }
            (
                Self::Read {
                    measured: measured @ false,
                    ..
                },
                Message::FileStatistics { size, .. },
            ) => {
                if size > maximum_size {
                    return Step::Fail(Error::TooLarge);
                }
                *measured = true;
                Step::Next(None)
            }
            // The file can grow, and a device file has no size.
            (Self::Read { content, .. }, Message::Data { data }) => {
                if (content.len() + data.len()) as u64 > maximum_size {
                    return Step::Abort(Error::TooLarge);
                }
                content.extend_from_slice(data);
                Step::Progress(content.len() as u64)
            }
            (
                Self::Read { content, .. },
                Message::DataEnd {
                    algorithm: HashAlgorithm::Sha256,
                    digest,
                },
            ) => {
                if Sha256::digest(&content)[..] == digest {
                    Step::Complete(Answer::Content(core::mem::take(content)))
                } else {
                    Step::Damaged
                }
            }
            (
                Self::Write {
                    content,
                    written,
                    block,
                    stage,
                    ..
                },
                Message::Done,
            ) => {
                match stage {
                    WriteStage::Begin => {}
                    WriteStage::Data => *written += next_block(content, *written, *block).len(),
                    WriteStage::End => return Step::Complete(Answer::Done),
                }
                let progress = (*stage == WriteStage::Data).then_some(*written as u64);
                *stage = if *written < content.len() {
                    WriteStage::Data
                } else {
                    WriteStage::End
                };
                Step::Next(progress)
            }
            (Self::Remove { .. }, Message::Done) => Step::Complete(Answer::Done),
            (Self::Run { started, .. }, Message::Done) => {
                *started = true;
                Step::Wait
            }
            // The `Done` before can be lost.
            (
                Self::Run {
                    started,
                    output_size,
                    ..
                },
                Message::Data { data },
            ) => {
                *started = true;
                *output_size = output_size.wrapping_add(data.len() as u32);
                Step::Output(data.into())
            }
            (
                Self::Run {
                    output_size: received,
                    ..
                },
                Message::Exited {
                    status,
                    output_size,
                },
            ) => Step::Complete(Answer::Exited {
                status,
                is_output_complete: *received == output_size,
            }),
            (
                Self::Screenshot { screenshot, .. },
                Message::DebugResponse(Response::Screenshot(format)),
            ) => {
                *screenshot = Some(format);
                Step::Wait
            }
            (Self::Screenshot { pixels, .. }, Message::DebugResponse(Response::Data(data))) => {
                if (pixels.len() + data.len()) as u64 > maximum_size {
                    return Step::Abort(Error::TooLarge);
                }
                pixels.extend_from_slice(data);
                Step::Progress(pixels.len() as u64)
            }
            (Self::Screenshot { screenshot, pixels }, Message::Done) => match *screenshot {
                Some(format) if format.byte_count() == Ok(pixels.len() as u32) => {
                    Step::Complete(Answer::Screenshot(format, core::mem::take(pixels)))
                }
                _ => Step::Damaged,
            },
            (Self::End, Message::Done) => Step::Ended,
            _ => Step::Abort(Error::Protocol),
        }
    }
}

fn next_block(content: &[u8], written: usize, block: usize) -> &[u8] {
    let rest = &content[written..];
    &rest[..rest.len().min(block).min(MAXIMUM_DATA)]
}
