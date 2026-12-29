//! JavaScript interface of the session of `xila-tools-console` and of the procedures of
//! `xila-tools-management`, for a web page.
//!
//! This crate changes only the types. A rule of the session or of a procedure belongs to
//! one of these two crates, so that `xila device` has it too.

#![cfg(target_arch = "wasm32")]

mod event;
mod operation;

use core::time::Duration;
use std::collections::VecDeque;

use console::{Error, Event, FrameLimit, Options, Password, Session};
use js_sys::{JsString, Uint8Array};
use management::{Procedure, Step};
use wasm_bindgen::prelude::*;

use event::{Request, completed, convert, error, object};

#[wasm_bindgen(typescript_custom_section)]
const TYPES: &str = include_str!("types.d.ts");

#[wasm_bindgen]
extern "C" {
    /// The fields of `Options` in `types.d.ts`.
    #[wasm_bindgen(typescript_type = "Options")]
    pub type SessionOptions;
    #[wasm_bindgen(method, getter, structural)]
    fn frames(this: &SessionOptions) -> Option<String>;
    #[wasm_bindgen(method, getter, structural, js_name = answerTimeout)]
    fn answer_timeout(this: &SessionOptions) -> Option<f64>;
    #[wasm_bindgen(method, getter, structural, js_name = maximumSize)]
    fn maximum_size(this: &SessionOptions) -> Option<f64>;
}

type Result = core::result::Result<(), JsValue>;

/// The settings of the serial port.
#[wasm_bindgen(js_name = serialSettings, unchecked_return_type = "SerialSettings")]
pub fn serial_settings() -> JsValue {
    object(&[
        ("baudRate", console::BAUD_RATE.into()),
        ("dataTerminalReady", true.into()),
        ("requestToSend", true.into()),
    ])
}

/// A session with one request in progress at any given time.
///
/// After each call, also of a request, send `takeOutput()` until it is `undefined`,
/// handle each `nextEvent()`, and set the timer for `nextDeadline()` again. Each time is
/// the value of `performance.now()`.
///
/// A request throws a `ConsoleError` when it cannot start.
#[wasm_bindgen]
pub struct ConsoleSession {
    session: Session,
    /// The answers of the session do not name their request.
    request: Request,
    /// The present operation of `manage`. The answers of the session belong to it.
    procedure: Option<Procedure<JsValue>>,
    /// The last step that the page got.
    step: Option<Step>,
    events: VecDeque<JsValue>,
}

#[wasm_bindgen]
impl ConsoleSession {
    #[wasm_bindgen(constructor)]
    pub fn new(options: Option<SessionOptions>) -> Self {
        let mut selected = Options::default();
        if let Some(options) = options {
            if options.frames().as_deref() == Some("long") {
                selected.frame_limit = FrameLimit::Long;
            }
            if let Some(timeout) = options.answer_timeout() {
                selected.answer_timeout = duration(timeout);
            }
            if let Some(size) = options.maximum_size() {
                selected.maximum_size = size as u64;
            }
        }
        Self {
            session: Session::new(selected),
            request: Request::Open,
            procedure: None,
            step: None,
            events: VecDeque::new(),
        }
    }

    /// Use bytes from the board.
    pub fn receive(&mut self, mut bytes: Vec<u8>, now: f64) {
        self.session.receive(&bytes, duration(now));
        // They can have a secret, for example the content of a file.
        console::erase(&mut bytes);
        self.handle_events();
    }

    /// Repeat a request, end it, or keep the session open, when this is necessary.
    pub fn advance(&mut self, now: f64) {
        self.session.advance(duration(now));
        self.handle_events();
    }

    /// The time of the next necessary `advance`. It can be in the past.
    #[wasm_bindgen(js_name = nextDeadline)]
    pub fn next_deadline(&self) -> Option<f64> {
        self.session.next_deadline().map(milliseconds)
    }

    /// The time of the last answer of the board. The status was correct at this time.
    #[wasm_bindgen(js_name = lastAnswer)]
    pub fn last_answer(&self) -> Option<f64> {
        self.session.last_answer().map(milliseconds)
    }

    /// The next bytes to send. They can have a password: overwrite them after the use.
    #[wasm_bindgen(js_name = takeOutput, unchecked_return_type = "Uint8Array<ArrayBuffer> | undefined")]
    pub fn take_output(&mut self) -> Option<Uint8Array> {
        let output = self.session.output();
        let bytes = (!output.is_empty()).then(|| Uint8Array::from(output));
        self.session.written(output.len());
        bytes
    }

    #[wasm_bindgen(js_name = nextEvent, unchecked_return_type = "ConsoleEvent | undefined")]
    pub fn next_event(&mut self) -> Option<JsValue> {
        self.events.pop_front()
    }

    /// Start a session, or start again after `closed`.
    pub fn open(&mut self) -> Result {
        self.start(Request::Open, Session::open)
    }

    /// Ask for the board and its firmware. Permitted before the sign-in.
    pub fn describe(&mut self) -> Result {
        self.start(Request::Describe, Session::describe)
    }

    pub fn authenticate(
        &mut self,
        #[wasm_bindgen(js_name = userName)] user_name: &str,
        #[wasm_bindgen(unchecked_param_type = "string")] password: &JsString,
    ) -> Result {
        let password = read_password(password);
        self.start(Request::Authenticate, |session| {
            session.authenticate(user_name, password)
        })
    }

    /// Create the first account of the board and sign in with it. A password that no
    /// board accepts throws `invalid-argument`.
    #[wasm_bindgen(js_name = createFirstAccount)]
    pub fn create_first_account(
        &mut self,
        #[wasm_bindgen(js_name = userName)] user_name: &str,
        #[wasm_bindgen(unchecked_param_type = "string")] password: &JsString,
    ) -> Result {
        let password = read_password(password);
        self.start(Request::CreateFirstAccount, |session| {
            session.create_first_account(user_name, password)
        })
    }

    /// Allow management sessions on this board.
    pub fn enable(&mut self) -> Result {
        self.start(Request::Enable, Session::enable)
    }

    pub fn statistics(&mut self, path: &str) -> Result {
        self.start(Request::Statistics, |session| session.statistics(path))
    }

    pub fn list(&mut self, path: &str) -> Result {
        self.start(Request::List, |session| session.list(path))
    }

    /// Read a complete file and check its digest.
    pub fn read(&mut self, path: &str) -> Result {
        self.start(Request::Read, |session| session.read(path))
    }

    /// Write a complete file. `mode` has the permission bits, at most `0o777`.
    ///
    /// The module copies `content`, and overwrites its copy at the end of the request.
    /// Check the size of a file first: memory that is not sufficient stops the module.
    pub fn write(&mut self, path: &str, content: Vec<u8>, mode: Option<f64>) -> Result {
        // JavaScript would cut a larger number to 16 bits.
        let mode = mode.map(|mode| {
            let bits = mode as u16;
            if f64::from(bits) == mode {
                bits
            } else {
                u16::MAX
            }
        });
        self.start(Request::Write, |session| session.write(path, content, mode))
    }

    /// Remove a file or an empty directory.
    pub fn remove(&mut self, path: &str) -> Result {
        self.start(Request::Remove, |session| session.remove(path))
    }

    /// Run a program: a name in `/applications/executables`, or an absolute path.
    ///
    /// The session closes with `no-answer` after `silenceTimeout` milliseconds without
    /// output. Without this value, the program has no limit, and only `interrupt` ends the
    /// request after a restart of the board.
    pub fn run(
        &mut self,
        path: &str,
        #[wasm_bindgen(js_name = commandArguments, unchecked_param_type = "readonly string[]")]
        arguments: Vec<String>,
        #[wasm_bindgen(js_name = silenceTimeout)] silence: Option<f64>,
    ) -> Result {
        let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
        self.start(Request::Run, |session| {
            session.run(path, &arguments, silence.map(duration))
        })
    }

    /// Start an operation with more than one request. `completed` or `failed` ends it. When
    /// the session is over too, `closed` follows.
    pub fn manage(
        &mut self,
        #[wasm_bindgen(unchecked_param_type = "Operation")] operation: &JsValue,
    ) -> Result {
        self.session
            .check_ready()
            .map_err(|reason| error(&reason))?;
        let mut procedure =
            operation::procedure(operation).ok_or_else(|| error(&Error::InvalidArgument))?;
        match procedure.start(&mut self.session) {
            Some(Ok(result)) => self.events.push_back(completed(result)),
            Some(Err(reason)) => return Err(operation::error(&reason)),
            None => {
                self.procedure = Some(procedure);
                self.step = None;
                self.show_step(0);
            }
        }
        Ok(())
    }

    /// End the session. The board shows its prompt again.
    pub fn end(&mut self) -> Result {
        self.start(self.request, Session::end)
    }

    /// Stop the present request or program with Control+C, and end the session.
    pub fn interrupt(&mut self) {
        self.session.interrupt();
        self.handle_events();
    }

    fn start(
        &mut self,
        request: Request,
        start: impl FnOnce(&mut Session) -> core::result::Result<(), console::Error>,
    ) -> Result {
        start(&mut self.session).map_err(|reason| error(&reason))?;
        self.request = request;
        Ok(())
    }

    /// Give the events of the session to the page or to the procedure. The procedure can
    /// start its next request then, so do this before the page takes the output.
    fn handle_events(&mut self) {
        while let Some(event) = self.session.next_event() {
            let Some(procedure) = &mut self.procedure else {
                self.events.push_back(convert(event, self.request));
                continue;
            };
            let (answer, closed) = match event {
                Event::Completed(answer) => (Ok(answer), None),
                Event::Failed(reason) => (Err(reason), None),
                // `Error::Closed` has the code of a request that is not permitted.
                Event::Closed(reason) => (
                    Err(reason.clone().unwrap_or(Error::NoAnswer)),
                    Some(Event::Closed(reason)),
                ),
                Event::Output(bytes) => {
                    procedure.output(&bytes);
                    continue;
                }
                Event::Progress(bytes) => {
                    self.show_step(bytes);
                    continue;
                }
                event => {
                    self.events.push_back(convert(event, self.request));
                    continue;
                }
            };
            let result = procedure.answer(&mut self.session, answer);
            self.show_step(0);
            if let Some(result) = result {
                self.procedure = None;
                self.events.push_back(match result {
                    Ok(result) => completed(result),
                    Err(reason) => event::failed(operation::error(&reason)),
                });
            }
            self.events
                .extend(closed.map(|event| convert(event, self.request)));
        }
    }

    /// Give the step of the procedure to the page when it is a new one. `bytes` is the
    /// progress of the present file.
    fn show_step(&mut self, bytes: u64) {
        let mut step = self.procedure.as_ref().and_then(Procedure::step);
        if let Some(Step::Send { sent, .. }) = &mut step {
            *sent += bytes;
        }
        if step != self.step {
            self.step = step;
            self.events.extend(step.map(operation::convert_step));
        }
    }
}

/// Whole microseconds, so that the time of [`milliseconds`] gives the same value again.
fn duration(milliseconds: f64) -> Duration {
    Duration::from_micros((milliseconds * 1000.0).round() as u64)
}

fn milliseconds(time: Duration) -> f64 {
    time.as_micros() as f64 / 1000.0
}

/// Copy a password to memory that does not move, because a move leaves a copy.
fn read_password(password: &JsString) -> Password {
    let units = (0..password.length()).map(|index| password.char_code_at(index) as u16);
    // A UTF-16 unit has at most three bytes in UTF-8.
    let mut copy = String::with_capacity(3 * password.length() as usize);
    copy.extend(char::decode_utf16(units).map(|unit| unit.unwrap_or(char::REPLACEMENT_CHARACTER)));
    copy.into()
}
