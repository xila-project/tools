//! Host sessions for the Xila console protocol.
//!
//! [`Session`] has no input, output, clock or thread. The caller gives it the
//! received bytes and the time, then takes the bytes to send and the events.
//! `xila device` and a web page thus use the same session.

#![cfg_attr(not(test), no_std)]

extern crate alloc;

mod answer;
mod error;
mod operation;
mod session;

pub use answer::{Answer, Entry, Event, FileStatistics, Identity, Status};
pub use console_protocol::{
    EntryKind, FailureCode, Services, SessionState,
    debugging::{PixelFormat, Screenshot},
    erase,
};
pub use error::Error;
pub use operation::Password;
pub use session::{BAUD_RATE, FrameLimit, Options, Session};

#[cfg(test)]
mod tests;

/// Compiles the example of the README.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct Readme;
