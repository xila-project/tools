use alloc::{collections::VecDeque, string::String, vec::Vec};
use core::time::Duration;

use console_protocol::{
    Event as Received, Frame, INTERRUPT, LineDecoder, MAXIMUM_DATA, MAXIMUM_LINE, Message,
    NO_REQUEST, SessionState, VERSION, encode_frame, erase,
};

use crate::{
    Answer, Error, Event, Identity, Status,
    operation::{Content, Operation, Password, Step, WriteStage},
};

/// First byte of the greeting of version 4 and older, which has no number.
const OLDER_GREETING: u8 = 0x81;
const START_COMMAND: &str = "transfer serve";
/// The end of the prompt `user@host:directory$ ` of the shell.
const SHELL_PROMPT_END: &[u8] = b"$ ";
/// Time without an answer before a repeat, and between two `Hello` of a session
/// without requests. The board ends a session of a user after 10 seconds.
const REPEAT_INTERVAL: Duration = Duration::from_secs(3);
/// A call of [`Session::advance`] that is later than this after its deadline comes from
/// a caller that did not run, for example because the computer slept.
const LATE: Duration = Duration::from_secs(1);
/// Damaged answers to one request before it fails.
const MAXIMUM_ATTEMPTS: u8 = 3;
/// Repeats of one `Run`. The board does not read them while the program runs, so each
/// one stays in the input of the console, at most 256 bytes with `FrameLimit::Short`.
const MAXIMUM_RUN_REPEATS: u8 = 10;

/// Speed of the serial port of each board, in bits per second. Assert DTR and RTS
/// while the port is open: a USB console sends only while DTR is asserted, and an
/// ESP32 board resets when only RTS is asserted.
pub const BAUD_RATE: u32 = 115_200;

/// Longest frame that the connection can carry.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FrameLimit {
    /// 256 characters: a serial bridge can queue no more. Correct for each board.
    #[default]
    Short,
    /// The largest frame of the protocol, for a pseudo terminal.
    Long,
}

impl FrameLimit {
    fn line(self) -> usize {
        match self {
            Self::Short => 256,
            Self::Long => MAXIMUM_LINE,
        }
    }

    /// File bytes in one frame. 176 bytes make a frame of 252 characters.
    fn data(self) -> usize {
        match self {
            Self::Short => 176,
            Self::Long => MAXIMUM_DATA,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    pub frame_limit: FrameLimit,
    /// Time without an answer before [`Error::NoAnswer`].
    pub answer_timeout: Duration,
    /// Largest file, list or screenshot that the session receives, in bytes. The
    /// session holds the complete answer in memory.
    pub maximum_size: u64,
}

impl Default for Options {
    /// The size is the largest flash memory of a board.
    fn default() -> Self {
        Self {
            frame_limit: FrameLimit::Short,
            answer_timeout: Duration::from_secs(10),
            maximum_size: 16 * 1024 * 1024,
        }
    }
}

/// The start of the responder in the shell of a person who is logged in.
#[derive(Default)]
struct Start {
    /// The part of the command that the shell did not send back yet.
    echo: Option<&'static str>,
    /// The last other text line after the command. It can be the reason of a
    /// refusal.
    last_line: Option<String>,
}

/// A session with one request in progress at any given time.
///
/// Call [`Self::receive`] for the received bytes and [`Self::advance`] at
/// [`Self::next_deadline`]. After each call, also of a request, send
/// [`Self::output`] and take each [`Self::next_event`]. The times come from one
/// clock that does not go back.
///
/// Each request that returns [`Ok`] ends with one [`Event::Completed`],
/// [`Event::Failed`] or [`Event::Closed`].
pub struct Session {
    options: Options,
    decoder: LineDecoder,
    /// Bytes to send. The memory is overwritten after the use, because it can
    /// have a password.
    output: Vec<u8>,
    events: VecDeque<Event>,
    /// [`None`] while the session is closed or opening.
    status: Option<Status>,
    /// Largest number of file bytes in one frame of this board.
    maximum_data: usize,
    /// Number of the last request.
    number: u8,
    operation: Option<Operation>,
    /// A request that waits for the end of [`Operation::KeepOpen`].
    next: Option<Operation>,
    start: Start,
    /// The last damaged frame of the present answer. The time limit does not start
    /// again, because each program can write such a frame.
    damaged: Option<Duration>,
    attempts: u8,
    /// Repeats of the present `Run`.
    run_repeats: u8,
    now: Duration,
    /// The last request. [`None`] until the caller gives the time.
    sent: Option<Duration>,
    /// The last sign of the board, or the start of the request.
    heard: Option<Duration>,
    /// The time limit is longer, one time only, because the caller was late.
    is_postponed: bool,
    /// The last answer to the present request or to a `Hello`.
    answered: Option<Duration>,
}

impl Drop for Session {
    /// The caller can stop before it sends a password.
    fn drop(&mut self) {
        erase(&mut self.output);
    }
}

impl Session {
    pub fn new(options: Options) -> Self {
        Self {
            options,
            decoder: LineDecoder::new(),
            // Enough for each output, so that no copy of a password stays in
            // memory that the vector released.
            output: Vec::with_capacity(4 * MAXIMUM_LINE),
            events: VecDeque::new(),
            status: None,
            maximum_data: 0,
            number: NO_REQUEST,
            operation: None,
            next: None,
            start: Start::default(),
            damaged: None,
            attempts: 0,
            run_repeats: 0,
            now: Duration::ZERO,
            sent: None,
            heard: None,
            is_postponed: false,
            answered: None,
        }
    }

    /// What the board permits, or [`None`] when the session is not open.
    pub fn status(&self) -> Option<Status> {
        self.status
    }

    /// The time of the last answer of the board. The status was correct at this time.
    pub fn last_answer(&self) -> Option<Duration> {
        self.answered
    }

    /// Bytes to send, in order.
    pub fn output(&self) -> &[u8] {
        &self.output
    }

    /// Remove `count` sent bytes from the start of [`Self::output`].
    pub fn written(&mut self, count: usize) {
        let rest = remove_start(&mut self.output, count);
        self.output.truncate(rest);
    }

    pub fn next_event(&mut self) -> Option<Event> {
        self.events.pop_front()
    }

    /// Start a session, or start again after [`Event::Closed`].
    ///
    /// The board answers at its login prompt. When a person is logged in, the
    /// session starts `transfer serve` at the shell prompt and has the rights of
    /// this person.
    pub fn open(&mut self) -> Result<(), Error> {
        self.request(Operation::Open)
    }

    /// Ask for the board and its firmware. Permitted before the sign-in.
    pub fn describe(&mut self) -> Result<(), Error> {
        self.request(Operation::Describe(Identity::default()))
    }

    /// Sign in with an account. The session overwrites the password at the end of
    /// the request.
    pub fn authenticate(&mut self, user_name: &str, password: Password) -> Result<(), Error> {
        self.sign_in(user_name, password, false)
    }

    /// Create the first account of the board and sign in with it. A password that
    /// no board accepts is [`Error::InvalidPassword`], before the session sends
    /// anything. Only the board checks the user name.
    pub fn create_first_account(
        &mut self,
        user_name: &str,
        password: Password,
    ) -> Result<(), Error> {
        self.sign_in(user_name, password, true)
    }

    fn sign_in(
        &mut self,
        user_name: &str,
        password: Password,
        creates_account: bool,
    ) -> Result<(), Error> {
        self.request(Operation::SignIn {
            creates_account,
            user_name: user_name.into(),
            password,
            greeted: false,
        })
    }

    /// Allow management sessions on this board.
    pub fn enable(&mut self) -> Result<(), Error> {
        self.request(Operation::Enable)
    }

    /// Ask for the type and the size of a path.
    pub fn statistics(&mut self, path: &str) -> Result<(), Error> {
        self.request(Operation::Statistics { path: path.into() })
    }

    pub fn list(&mut self, path: &str) -> Result<(), Error> {
        self.request(Operation::List {
            path: path.into(),
            entries: Vec::new(),
            size: 0,
        })
    }

    /// Read a complete file and check its digest.
    pub fn read(&mut self, path: &str) -> Result<(), Error> {
        self.request(Operation::Read {
            path: path.into(),
            content: Vec::new(),
            measured: false,
        })
    }

    /// Write a complete file. The board checks its digest before it replaces the
    /// destination.
    ///
    /// `mode` has the permission bits, at most `0o777`. The board selects them
    /// when `mode` is [`None`]. The session overwrites the content at the end of the
    /// request.
    pub fn write(&mut self, path: &str, content: Vec<u8>, mode: Option<u16>) -> Result<(), Error> {
        let content = Content::from(content);
        if mode.is_some_and(|mode| mode > 0o777) {
            return Err(Error::InvalidArgument);
        }
        self.request(Operation::Write {
            path: path.into(),
            mode,
            content,
            written: 0,
            block: self.maximum_data.min(self.options.frame_limit.data()),
            stage: WriteStage::Begin,
        })
    }

    /// Remove a file or an empty directory.
    pub fn remove(&mut self, path: &str) -> Result<(), Error> {
        self.request(Operation::Remove { path: path.into() })
    }

    /// Run a program: a name in `/applications/executables`, or an absolute
    /// path. Its output arrives as [`Event::Output`].
    ///
    /// The session closes with [`Error::NoAnswer`] when no frame arrives for the
    /// time `silence`, or when the board does not confirm the start of the program.
    /// Other console text, for example the log, does not restart this time.
    ///
    /// The session also closes with this error, and without Control+C, when another
    /// responder starts on the console.
    ///
    /// The board sends nothing when it restarts during the program. Without
    /// `silence`, only [`Self::interrupt`] ends the request then.
    pub fn run(
        &mut self,
        path: &str,
        arguments: &[&str],
        silence: Option<Duration>,
    ) -> Result<(), Error> {
        if arguments == [""] || arguments.iter().any(|argument| argument.contains('\0')) {
            return Err(Error::InvalidArgument);
        }
        self.request(Operation::Run {
            path: path.into(),
            arguments: arguments.join("\0"),
            started: false,
            output_size: 0,
            silence,
        })
    }

    pub fn screenshot(&mut self) -> Result<(), Error> {
        self.request(Operation::Screenshot {
            screenshot: None,
            pixels: Vec::new(),
        })
    }

    /// End the session. The board shows its prompt again.
    pub fn end(&mut self) -> Result<(), Error> {
        self.request(Operation::End)
    }

    /// Stop the present request or program with Control+C, and end the session.
    pub fn interrupt(&mut self) {
        self.close(None, true);
    }

    /// Use bytes from the board.
    pub fn receive(&mut self, bytes: &[u8], now: Duration) {
        self.set_time(now);
        let mut decoder = core::mem::take(&mut self.decoder);
        for &byte in bytes {
            if self.is_closed() {
                break;
            }
            let event = decoder.push(byte);
            let ends_frame = matches!(event, Some(Received::Line { frame: Some(_), .. }));
            match event {
                Some(Received::Line {
                    frame: Some(Ok(frame)),
                    ..
                }) => self.receive_frame(frame),
                Some(Received::Line {
                    frame: Some(Err(_)),
                    ..
                }) => self.damaged = Some(now),
                Some(Received::Overflow) => {
                    // A program can write a long line, and its last frame is short.
                    if !matches!(self.operation, Some(Operation::Run { started: true, .. })) {
                        self.damaged = Some(now);
                    }
                }
                Some(Received::Line { text, frame: None }) => {
                    self.receive_text(text, byte == b'\n');
                }
                Some(Received::Interrupt) | None => {}
            }
            if ends_frame {
                // The terminal can send a frame with a password back.
                #[cfg(test)]
                crate::tests::ERASED_FRAMES.with(|count| count.set(count.get() + 1));
                decoder.erase();
            }
            if matches!(self.operation, Some(Operation::Open))
                && decoder.partial_line().ends_with(SHELL_PROMPT_END)
            {
                self.receive_shell_prompt();
            }
        }
        self.decoder = decoder;
        self.set_time(now);
    }

    /// Do what is necessary at the time `now`: repeat a request, end it, or keep
    /// the session open.
    ///
    /// Give the bytes that wait at the port to [`Self::receive`] first. After a late
    /// call, the session waits for them before it closes.
    pub fn advance(&mut self, now: Duration) {
        let is_late = self
            .next_deadline()
            .is_some_and(|deadline| now > deadline.saturating_add(LATE));
        self.set_time(now);
        let Some(heard) = self.heard.filter(|_| !self.is_closed()) else {
            return;
        };
        let Some(operation) = &self.operation else {
            if now >= heard + REPEAT_INTERVAL {
                self.begin(Operation::KeepOpen);
                self.set_time(now);
            }
            return;
        };
        if let Some(timeout) = self.answer_timeout(operation)
            && now >= heard.saturating_add(timeout)
        {
            if is_late && !self.is_postponed {
                self.is_postponed = true;
                self.heard = Some(now);
                return;
            }
            // Without an answer to `End`, the session is over too.
            let ended = matches!(operation, Operation::End);
            self.close((!ended).then_some(Error::NoAnswer), !ended);
        } else if self.repeat_time().is_some_and(|time| now >= time) {
            self.repeat();
        }
    }

    /// The time of the next necessary [`Self::advance`].
    pub fn next_deadline(&self) -> Option<Duration> {
        if self.is_closed() {
            return None;
        }
        let Some(heard) = self.heard else {
            return Some(self.now);
        };
        let Some(operation) = &self.operation else {
            return Some(heard + REPEAT_INTERVAL);
        };
        let end = self
            .answer_timeout(operation)
            .map(|timeout| heard.saturating_add(timeout));
        match (end, self.repeat_time()) {
            (Some(end), Some(repeat)) => Some(end.min(repeat)),
            (end, repeat) => end.or(repeat),
        }
    }

    fn is_closed(&self) -> bool {
        self.status.is_none() && self.operation.is_none()
    }

    /// The time of a new request is the first one that the caller gives after it.
    fn set_time(&mut self, now: Duration) {
        self.now = now;
        self.sent.get_or_insert(now);
        self.heard.get_or_insert(now);
    }

    fn answer_timeout(&self, operation: &Operation) -> Option<Duration> {
        match operation {
            Operation::Run {
                started: true,
                silence,
                ..
            } => *silence,
            Operation::End => Some(REPEAT_INTERVAL),
            _ => Some(self.options.answer_timeout),
        }
    }

    fn repeat_time(&self) -> Option<Duration> {
        match self.operation {
            // A repeat of `End` could go to the shell.
            None | Some(Operation::End) => return None,
            // The board reads no request while the program runs. Only a damaged frame
            // can be the last one of the answer.
            Some(Operation::Run { .. }) if self.damaged.is_none() => return None,
            _ => {}
        }
        Some(self.sent.max(self.heard).max(self.damaged)? + REPEAT_INTERVAL)
    }

    /// Whether a request for a file or a program can start now.
    pub fn check_ready(&self) -> Result<(), Error> {
        let path = String::new();
        self.check_request(&Operation::Statistics { path })
    }

    fn check_request(&self, operation: &Operation) -> Result<(), Error> {
        if self.next.is_some() || !matches!(self.operation, None | Some(Operation::KeepOpen)) {
            return Err(Error::Busy);
        }
        self.check(operation)
    }

    fn request(&mut self, operation: Operation) -> Result<(), Error> {
        self.check_request(&operation)?;
        if self.operation.is_some() {
            self.next = Some(operation);
        } else {
            self.begin(operation);
        }
        Ok(())
    }

    /// Whether the session permits the request and the frame limit can carry it.
    fn check(&self, operation: &Operation) -> Result<(), Error> {
        if matches!(operation, Operation::Open) {
            return Ok(());
        }
        let Status { state, services } = self.status.ok_or(Error::Closed)?;
        let signed_in = matches!(state, SessionState::Unprivileged | SessionState::Privileged);
        let (permitted, supported) = match operation {
            Operation::Open | Operation::KeepOpen | Operation::Describe(_) | Operation::End => {
                (true, true)
            }
            Operation::SignIn {
                creates_account: true,
                ..
            } => (state == SessionState::AccountRequired, true),
            Operation::SignIn { .. } => (state == SessionState::SignInRequired, true),
            Operation::Enable => (state == SessionState::Disabled, true),
            Operation::Screenshot { .. } => (signed_in, services.debugging),
            _ => (signed_in, services.file_transfer),
        };
        if !permitted {
            return Err(Error::NotPermitted);
        }
        if !supported {
            return Err(Error::Unsupported);
        }
        if let Operation::SignIn {
            creates_account: true,
            password,
            ..
        } = operation
            && !password.is_valid_for_new_account()
        {
            return Err(Error::InvalidPassword);
        }
        let mut line = [0; MAXIMUM_LINE];
        let length = encode_frame(self.number, &operation.largest_message(), &mut line);
        erase(&mut line);
        if length.is_ok_and(|length| length <= self.options.frame_limit.line()) {
            Ok(())
        } else if matches!(operation, Operation::SignIn { .. }) {
            Err(Error::CredentialsTooLong)
        } else {
            Err(Error::TooLong)
        }
    }

    fn begin(&mut self, operation: Operation) {
        if matches!(operation, Operation::Open) {
            self.start = Start::default();
            self.status = None;
        }
        self.operation = Some(operation);
        self.attempts = 0;
        self.run_repeats = 0;
        self.heard = None;
        self.is_postponed = false;
        self.send_new();
    }

    /// Send the message of the operation with a new number.
    fn send_new(&mut self) {
        self.number = match self.number {
            u8::MAX => 1,
            number => number + 1,
        };
        self.damaged = None;
        self.sent = None;
        self.send();
    }

    fn send(&mut self) {
        let mut line = [0; MAXIMUM_LINE];
        // `check` accepted the request, and its other messages are shorter.
        let length = self
            .operation
            .as_ref()
            .and_then(|operation| encode_frame(self.number, &operation.message(), &mut line).ok());
        self.output
            .extend_from_slice(&line[..length.unwrap_or_default()]);
        erase(&mut line);
    }

    fn repeat(&mut self) {
        let sent = self.sent.replace(self.now);
        // The caller did not send the last request yet.
        if !self.output.is_empty() {
            return;
        }
        if self.answered > sent {
            // The answer started, and its end was lost.
            self.damaged = Some(self.now);
        }
        if self.operation.as_mut().is_some_and(Operation::restart) {
            self.repeat_long_answer();
        } else {
            if matches!(self.operation, Some(Operation::Run { .. })) {
                if self.run_repeats == MAXIMUM_RUN_REPEATS {
                    // The time limit of the caller decides.
                    self.damaged = None;
                    return;
                }
                self.run_repeats += 1;
                // The board answers a repeat at once. Later damage has another reason,
                // for example a program that writes to the console.
                let deadline = sent.map(|sent| sent + REPEAT_INTERVAL);
                if self.damaged > deadline {
                    self.attempts = 0;
                }
                self.attempts += 1;
                if self.attempts > MAXIMUM_ATTEMPTS {
                    return self.close(Some(Error::Damaged), true);
                }
                self.damaged = None;
            }
            // With the same number, the board sends the last frame of its answer again
            // and does nothing else.
            self.send();
        }
        self.set_time(self.now);
    }

    fn repeat_long_answer(&mut self) {
        // A request without any answer has the time limit only.
        self.attempts += u8::from(self.damaged.is_some());
        if self.attempts >= MAXIMUM_ATTEMPTS {
            return self.fail(Error::Damaged);
        }
        self.send_new();
    }

    fn receive_frame(&mut self, Frame { number, message }: Frame<'_>) {
        let Ok(message) = message else {
            if matches!(self.operation, Some(Operation::Open)) && number == OLDER_GREETING {
                self.close(Some(Error::DeviceOlder), true);
            }
            return;
        };
        // The terminal can send a request back.
        if message.is_request() {
            return;
        }
        if number == NO_REQUEST
            && matches!(message, Message::Welcome { .. })
            && matches!(self.operation, Some(Operation::Run { .. }))
        {
            // Another responder started. It does not know the number of the request,
            // so a repeat could start the program again.
            return self.close(Some(Error::NoAnswer), false);
        }
        // A late answer must not postpone the time limit of the present request.
        let is_greeting = number == NO_REQUEST && matches!(self.operation, Some(Operation::Open));
        if number != self.number && !is_greeting {
            return;
        }
        self.heard = Some(self.now);
        self.answered = Some(self.now);
        self.is_postponed = false;
        if matches!(self.operation, Some(Operation::Run { .. })) {
            // The damaged frame before this one was not the last one.
            self.damaged = None;
            self.attempts = 0;
        }
        let status = match message {
            Message::Welcome { version, .. } if version != VERSION => {
                return self.close(Some(other_version(version)), true);
            }
            Message::UnsupportedVersion {
                maximum_version, ..
            } => return self.close(Some(other_version(maximum_version)), true),
            // A responder starts. Its state comes with the answer to `Hello`.
            Message::Welcome { .. } if is_greeting => return self.send_new(),
            Message::Welcome {
                state,
                services,
                maximum_data,
                ..
            } if maximum_data > 0 => {
                self.maximum_data = usize::from(maximum_data);
                Some(Status { state, services })
            }
            _ if is_greeting => return,
            _ => None,
        };
        let Some(operation) = &mut self.operation else {
            return;
        };
        if self.damaged.is_some() && operation.has_long_answer() {
            // Wait for the end of the answer.
            if matches!(
                message,
                Message::Done | Message::DataEnd { .. } | Message::Failure { .. }
            ) {
                operation.restart();
                self.repeat_long_answer();
            }
            return;
        }
        let step = match message {
            Message::Failure { code, text } => Step::Fail(Error::Refused {
                code,
                text: text.into(),
            }),
            message => operation.accept(message, status, self.options.maximum_size),
        };
        let is_answer = matches!(step, Step::Complete(Answer::Status(_)));
        if let Some(status) = status
            && self.status.replace(status) != Some(status)
            && (!is_answer || matches!(operation, Operation::KeepOpen))
        {
            self.events.push_back(Event::Status(status));
        }
        match step {
            Step::Wait => {}
            Step::Progress(bytes) => self.events.push_back(Event::Progress(bytes)),
            Step::Output(bytes) => self.events.push_back(Event::Output(bytes)),
            Step::Next(progress) => {
                self.events.extend(progress.map(Event::Progress));
                self.send_new();
            }
            Step::Complete(answer) => self.finish(Event::Completed(answer)),
            Step::Fail(error) => self.fail(error),
            Step::Abort(error) => self.close(Some(error), true),
            Step::Damaged => {
                self.damaged = Some(self.now);
                operation.restart();
                self.repeat_long_answer();
            }
            Step::Ended => self.close(None, false),
        }
    }

    fn receive_text(&mut self, text: &[u8], ends_line: bool) {
        if let Some(echo) = &mut self.start.echo
            && ends_line
        {
            // The prompt can carry the cursor save sequence.
            let text = String::from_utf8_lossy(text).replace("\x1b7", "");
            let text = text.trim();
            if !text.is_empty() && !text.ends_with('$') {
                // The shell breaks a long echo into console rows. The first row
                // also holds the prompt.
                let part = match text.rsplit_once("$ ") {
                    Some((_, part)) if *echo == START_COMMAND => part,
                    _ => text,
                };
                match echo.strip_prefix(part) {
                    Some(rest) => *echo = rest.trim_start(),
                    None => self.start.last_line = Some(text.into()),
                }
            }
        }
        let mut text = text.to_vec();
        if ends_line {
            text.push(b'\n');
        }
        self.events.push_back(Event::Text(text));
    }

    /// A person is logged in, and the shell waits for a command.
    fn receive_shell_prompt(&mut self) {
        if self.start.echo.is_none() {
            self.start.echo = Some(START_COMMAND);
            self.output.extend_from_slice(START_COMMAND.as_bytes());
            self.output.push(b'\n');
            self.sent = Some(self.now);
            self.heard = Some(self.now);
        } else if let Some(line) = self.start.last_line.take() {
            // The command ended without a greeting.
            self.close(Some(Error::NotAvailable(line)), false);
        }
    }

    fn fail(&mut self, error: Error) {
        if self.status.is_none() {
            return self.close(Some(error), true);
        }
        self.finish(Event::Failed(error));
    }

    fn finish(&mut self, event: Event) {
        if !matches!(self.operation.take(), Some(Operation::KeepOpen)) {
            self.events.push_back(event);
        }
        if let Some(next) = self.next.take() {
            // The status can be another one now.
            match self.check(&next) {
                Ok(()) => self.begin(next),
                Err(error) => self.events.push_back(Event::Failed(error)),
            }
        }
    }

    fn close(&mut self, error: Option<Error>, interrupt: bool) {
        if self.is_closed() {
            return;
        }
        // Without an answer and a command, nothing runs that can be stopped.
        let started = self.status.is_some() || self.start.echo.is_some();
        self.written(self.output.len());
        if interrupt && started {
            self.output.push(INTERRUPT);
        }
        self.status = None;
        self.operation = None;
        self.next = None;
        self.start = Start::default();
        self.events.push_back(Event::Closed(error));
    }
}

/// Remove `count` bytes from the start, and overwrite the bytes that become free
/// at the end. Return the number of the other bytes.
pub(crate) fn remove_start(bytes: &mut [u8], count: usize) -> usize {
    let count = count.min(bytes.len());
    let rest = bytes.len() - count;
    bytes.copy_within(count.., 0);
    erase(&mut bytes[rest..]);
    rest
}

fn other_version(version: u8) -> Error {
    if version < VERSION {
        Error::DeviceOlder
    } else {
        Error::HostOlder
    }
}
