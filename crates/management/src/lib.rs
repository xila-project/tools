//! Management of a Xila device over a [`Session`](console::Session).
//!
//! Each function returns a [`Procedure`], a sequence of requests. The crate has no
//! input, output, clock or thread, as the session. The caller gives each answer of
//! the session to the procedure. `xila device` and a web page thus use the same
//! sequences.

#![no_std]

extern crate alloc;

mod applications;
mod error;
mod installation;
mod procedure;
mod settings;

pub use applications::{Application, applications, recover, remove};
pub use error::{Error, Problem, Report};
pub use installation::{Installation, Installed, Step, install};
pub use procedure::Procedure;
pub use settings::{
    Setting, Settings, TimeZone, Wifi, change_settings, restart, set_wifi, settings,
};

#[cfg(test)]
mod tests;

/// Compiles the example of the README.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct Readme;
