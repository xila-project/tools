//! Host sessions for the Xila console protocol on an open byte stream.

use std::fmt;
use std::io::{self, BufReader, Read, Write};
#[cfg(feature = "file_transfer")]
use std::time::{Duration, Instant};

#[cfg(feature = "file_transfer")]
mod transfer;
#[cfg(feature = "file_transfer")]
pub use transfer::TransportKind;

pub use console_protocol::{
    EntryKind, Services,
    debugging::{PixelFormat, Screenshot},
};
use console_protocol::{
    Event, FailureCode, LineDecoder, MAXIMUM_DATA, MAXIMUM_LINE, Message, VERSION,
    debugging::{Request, Response},
    select_version,
};

const START_COMMAND: &str = "transfer serve";
/// The end of the prompt `user@host:directory$ ` of the shell.
const SHELL_PROMPT_END: &[u8] = b"$ ";
/// Maximum number of `Welcome` frames with an unknown version skipped while
/// waiting for the answer to `Hello`.
const MAXIMUM_SKIPPED_GREETINGS: usize = 4;

/// Metadata for a device file system entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileStatistics {
    pub kind: EntryKind,
    pub size: u64,
}

/// A session with one request in progress at any given time.
///
/// The caller configures timeouts for the transport. If a method fails, close
/// the transport or start a fresh session before sending another request. One
/// failure is an exception: after [`Session::statistics`] reports
/// [`io::ErrorKind::NotFound`], the session accepts the next request.
pub struct Session<Transport> {
    transport: BufReader<Transport>,
    decoder: LineDecoder,
    output: [u8; MAXIMUM_LINE],
    services: Services,
    privileged: bool,
    maximum_data: u16,
    /// The last text line after the start command that is not its echo.
    rejected: Option<String>,
    #[cfg(feature = "file_transfer")]
    transport_kind: TransportKind,
    #[cfg(feature = "file_transfer")]
    response_timeout: Option<Duration>,
}

impl<Transport: Read + Write> Session<Transport> {
    /// Start the responder on an already authenticated shell.
    ///
    /// Send a carriage return, then type the start command only after a shell prompt
    /// shows. Text before the prompt is ignored. At a login prompt, the
    /// carriage return is one empty answer. After the command, the greeting can
    /// follow other text, such as a log line of the device. The last such line is
    /// the error when the shell prompt returns or no greeting arrives. A failed
    /// start after the command sends the console interrupt.
    pub fn start_on_console(transport: Transport) -> io::Result<Self> {
        Self::new(transport).start_responder()
    }

    /// Start the responder on an authenticated shell with explicit transport limits.
    ///
    /// The transport can return shorter read timeouts to poll for cancellation.
    #[cfg(feature = "file_transfer")]
    pub fn start_on_console_with_transport(
        transport: Transport,
        transport_kind: TransportKind,
        idle_timeout: Duration,
    ) -> io::Result<Self> {
        let mut session = Self::new(transport);
        session.transport_kind = transport_kind;
        session.response_timeout = Some(idle_timeout);
        session.start_responder()
    }

    fn start_responder(mut self) -> io::Result<Self> {
        self.await_shell_prompt()?;
        let transport = self.transport.get_mut();
        writeln!(transport, "{START_COMMAND}")?;
        transport.flush()?;
        if let Err(error) = self.greet(Some(START_COMMAND), false) {
            // The responder can run: stop it, or it holds the console until
            // its idle timeout.
            let _ = self.write_interrupt();
            return Err(error);
        }
        Ok(self)
    }

    /// Send a carriage return and wait for the shell prompt. A login prompt never
    /// receives text, because nothing else is typed without a shell prompt.
    fn await_shell_prompt(&mut self) -> io::Result<()> {
        let transport = self.transport.get_mut();
        // Not a line feed: the line editor of the device drops a line feed that
        // follows a carriage return, which a terminal sends for Enter.
        transport.write_all(b"\r")?;
        transport.flush()?;
        #[cfg(feature = "file_transfer")]
        let start = Instant::now();
        let mut byte = [0];
        while !self.decoder.partial_line().ends_with(SHELL_PROMPT_END) {
            #[cfg(feature = "file_transfer")]
            if self
                .response_timeout
                .is_some_and(|timeout| start.elapsed() >= timeout)
            {
                return Err(no_shell_prompt());
            }
            match self.transport.read_exact(&mut byte) {
                Ok(()) => {
                    self.decoder.push(byte[0]);
                }
                Err(error) if error.kind() == io::ErrorKind::TimedOut => {
                    #[cfg(feature = "file_transfer")]
                    if self.response_timeout.is_some() {
                        continue;
                    }
                    return Err(no_shell_prompt());
                }
                Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => {
                    return Err(no_shell_prompt());
                }
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    /// Wait for the greeting on an already started transport.
    pub fn accept(transport: Transport) -> io::Result<Self> {
        Self::accept_greeting(transport, None)
    }

    fn accept_greeting(transport: Transport, command: Option<&str>) -> io::Result<Self> {
        let mut session = Self::new(transport);
        session.greet(command, false)?;
        Ok(session)
    }

    fn new(transport: Transport) -> Self {
        Self {
            transport: BufReader::new(transport),
            decoder: LineDecoder::new(),
            output: [0; MAXIMUM_LINE],
            services: Services::default(),
            privileged: false,
            maximum_data: 0,
            rejected: None,
            #[cfg(feature = "file_transfer")]
            transport_kind: TransportKind::Serial,
            #[cfg(feature = "file_transfer")]
            response_timeout: None,
        }
    }

    /// Request a greeting from an already started responder. Use this when
    /// opening a port can discard the initial greeting. The transport must
    /// also have a read timeout to bound a read when the device is silent.
    #[cfg(feature = "file_transfer")]
    pub fn connect(
        transport: Transport,
        transport_kind: TransportKind,
        timeout: Duration,
    ) -> io::Result<Self> {
        let mut session = Self::new(transport);
        session.transport_kind = transport_kind;
        session.response_timeout = Some(timeout);
        session.send(Message::Hello {
            minimum_version: VERSION,
            maximum_version: VERSION,
        })?;
        session.greet(None, true)?;
        Ok(session)
    }

    fn greet(&mut self, command: Option<&str>, mut hello_sent: bool) -> io::Result<()> {
        enum Greeting {
            Accepted {
                services: Services,
                privileged: bool,
                maximum_data: u16,
            },
            OtherVersion(u8),
        }
        let mut skipped = 0usize;
        let mut seen_version: Option<(u8, u8)> = None;
        loop {
            let outcome = self.receive(command, |message| match message {
                Message::Welcome {
                    version,
                    privileged,
                    maximum_data,
                    services,
                } if select_version(version, version, VERSION, VERSION).is_some() => {
                    if (1..=MAXIMUM_DATA as u16).contains(&maximum_data) {
                        Ok(Some(Greeting::Accepted {
                            services,
                            privileged,
                            maximum_data,
                        }))
                    } else {
                        Err(invalid_data("Unsupported console protocol parameters."))
                    }
                }
                Message::Welcome { version, .. } => Ok(Some(Greeting::OtherVersion(version))),
                Message::UnsupportedVersion {
                    minimum_version,
                    maximum_version,
                } => Err(other_version(minimum_version, maximum_version)),
                _ => Err(invalid_data("Expected the console greeting.")),
            });
            match outcome {
                Ok(Greeting::Accepted {
                    services,
                    privileged,
                    maximum_data,
                }) => {
                    self.services = services;
                    self.privileged = privileged;
                    self.maximum_data = maximum_data;
                    return Ok(());
                }
                Ok(Greeting::OtherVersion(version)) => {
                    // A device greets with its highest version. With an older
                    // one there is no common version, and version 3 does not
                    // answer a `Hello` with a range.
                    if version < VERSION {
                        return Err(other_version(version, version));
                    }
                    seen_version = Some((version, version));
                    if skipped >= MAXIMUM_SKIPPED_GREETINGS {
                        return Err(other_version(version, version));
                    }
                    skipped += 1;
                    if !hello_sent {
                        self.send(Message::Hello {
                            minimum_version: VERSION,
                            maximum_version: VERSION,
                        })?;
                        hello_sent = true;
                    }
                }
                Err(error) => {
                    if let Some((minimum, maximum)) = seen_version
                        && matches!(
                            error.kind(),
                            io::ErrorKind::TimedOut | io::ErrorKind::UnexpectedEof
                        )
                    {
                        return Err(other_version(minimum, maximum));
                    }
                    return Err(match self.rejected.take() {
                        // No greeting arrived: the line can be the reason.
                        Some(text)
                            if matches!(
                                error.kind(),
                                io::ErrorKind::TimedOut | io::ErrorKind::UnexpectedEof
                            ) =>
                        {
                            io::Error::other(text)
                        }
                        _ => error,
                    });
                }
            }
        }
    }

    pub fn services(&self) -> Services {
        self.services
    }

    pub fn privileged(&self) -> bool {
        self.privileged
    }

    pub fn maximum_data(&self) -> u16 {
        self.maximum_data
    }

    /// Read the type and size of a device path.
    pub fn statistics(&mut self, path: &str) -> io::Result<FileStatistics> {
        self.require_file_transfer()?;
        self.send(Message::Statistics { path })?;
        self.receive(None, |message| match message {
            Message::FileStatistics { kind, size } => Ok(Some(FileStatistics { kind, size })),
            _ => Err(invalid_data("Expected file statistics.")),
        })
    }

    /// Stream one screenshot to `output` and return its format on completion.
    ///
    /// The caller must discard any partial output if this method returns an error.
    pub fn screenshot(&mut self, output: &mut impl Write) -> io::Result<Screenshot> {
        if !self.services.debugging {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "Debugging is unavailable.",
            ));
        }
        self.send(Message::DebugRequest(Request::Screenshot))?;
        let screenshot = self.receive(None, |message| match message {
            Message::DebugResponse(Response::Screenshot(screenshot)) => Ok(Some(screenshot)),
            _ => Err(invalid_data("Expected screenshot dimensions and format.")),
        })?;
        let mut remaining = screenshot.byte_count().map_err(invalid_data)?;
        self.receive(None, |message| match message {
            Message::DebugResponse(Response::Data(data)) if data.len() as u32 <= remaining => {
                output.write_all(data)?;
                remaining -= data.len() as u32;
                Ok(None)
            }
            Message::Done if remaining == 0 => Ok(Some(screenshot)),
            _ => Err(invalid_data(
                "Screenshot data does not match its dimensions.",
            )),
        })
    }

    /// End the session and release the stream.
    pub fn finish(mut self) -> io::Result<()> {
        self.send(Message::End)?;
        self.receive(None, |message| match message {
            Message::Done => Ok(Some(())),
            _ => Err(invalid_data("Expected the end of the session.")),
        })
    }

    fn require_file_transfer(&self) -> io::Result<()> {
        if self.services.file_transfer {
            Ok(())
        } else {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "File transfer is unavailable.",
            ))
        }
    }

    fn write_interrupt(&mut self) -> io::Result<()> {
        let transport = self.transport.get_mut();
        transport.write_all(&[console_protocol::INTERRUPT])?;
        transport.flush()
    }

    fn send(&mut self, message: Message<'_>) -> io::Result<()> {
        let length = console_protocol::encode_frame(&message, &mut self.output)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error.to_string()))?;
        #[cfg(feature = "file_transfer")]
        if self.transport_kind == TransportKind::Serial && length > transfer::SERIAL_FRAME_LIMIT {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "The request exceeds the serial frame limit. Use a shorter device path or fewer arguments.",
            ));
        }
        let transport = self.transport.get_mut();
        transport.write_all(&self.output[..length])?;
        transport.flush()
    }

    fn receive<ResultValue>(
        &mut self,
        command: Option<&str>,
        receive: impl FnMut(Message<'_>) -> io::Result<Option<ResultValue>>,
    ) -> io::Result<ResultValue> {
        self.receive_with_text(command, None, receive)
    }

    fn receive_with_text<ResultValue>(
        &mut self,
        command: Option<&str>,
        mut text_output: Option<&mut dyn Write>,
        mut receive: impl FnMut(Message<'_>) -> io::Result<Option<ResultValue>>,
    ) -> io::Result<ResultValue> {
        let mut byte = [0];
        // The part of the command echo that did not arrive yet.
        let mut echo = command.unwrap_or_default();
        #[cfg(feature = "file_transfer")]
        let mut last_response = Instant::now();
        loop {
            // The shell shows its prompt again: the command ended without a greeting.
            if command.is_some()
                && self.decoder.partial_line().ends_with(SHELL_PROMPT_END)
                && let Some(text) = self.rejected.take()
            {
                return Err(io::Error::other(text));
            }
            #[cfg(feature = "file_transfer")]
            if self
                .response_timeout
                .is_some_and(|timeout| last_response.elapsed() >= timeout)
            {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "The device did not send a response.",
                ));
            }
            match self.transport.read_exact(&mut byte) {
                #[cfg(feature = "file_transfer")]
                Err(error)
                    if error.kind() == io::ErrorKind::TimedOut
                        && self.response_timeout.is_some() =>
                {
                    continue;
                }
                Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "The device closed the connection.",
                    ));
                }
                result => result?,
            }
            #[cfg(feature = "file_transfer")]
            if text_output.is_some() {
                last_response = Instant::now();
            }
            match self.decoder.push(byte[0]) {
                // A frame of an earlier session, also a failure, can still
                // arrive after the command that starts a new responder.
                Some(Event::Line {
                    frame: Some(Ok(message)),
                    ..
                }) if command.is_some()
                    && !matches!(
                        message,
                        Message::Welcome { .. } | Message::UnsupportedVersion { .. }
                    ) => {}
                Some(Event::Line {
                    frame: Some(Ok(Message::Failure { code, text })),
                    ..
                }) => {
                    let kind = match code {
                        FailureCode::PermissionDenied => io::ErrorKind::PermissionDenied,
                        FailureCode::NotFound => io::ErrorKind::NotFound,
                        FailureCode::DigestMismatch | FailureCode::SizeMismatch => {
                            io::ErrorKind::InvalidData
                        }
                        _ => io::ErrorKind::Other,
                    };
                    let text = if code == FailureCode::PermissionDenied {
                        format!("Permission denied: {text}")
                    } else {
                        format!("{code:?}: {text}")
                    };
                    return Err(io::Error::new(kind, text));
                }
                Some(Event::Line {
                    frame: Some(Err(console_protocol::Error::InvalidChecksum)),
                    ..
                }) => return Err(invalid_data("The console frame failed its CRC check.")),
                Some(Event::Line {
                    frame: Some(Ok(Message::Welcome { .. })),
                    ..
                }) if self.maximum_data != 0 => {
                    // There can be both an initial greeting and a reply to Hello.
                }
                Some(Event::Line {
                    frame: Some(Ok(message)),
                    ..
                }) if !message.is_request() => {
                    if let Some(result) = receive(message)? {
                        return Ok(result);
                    }
                    #[cfg(feature = "file_transfer")]
                    {
                        last_response = Instant::now();
                    }
                }
                Some(Event::Line { text, frame: None }) => {
                    if let Some(command) = command
                        && byte[0] == b'\n'
                    {
                        // The prompt can carry the cursor save sequence.
                        let text = String::from_utf8_lossy(text).replace("\x1b7", "");
                        let text = text.trim();
                        if !text.is_empty() && !text.ends_with('$') {
                            // The shell breaks a long echo into console rows.
                            // The first row also holds the prompt.
                            let part = match text.rsplit_once("$ ") {
                                Some((_, part)) if echo == command => part,
                                _ => text,
                            };
                            match echo.strip_prefix(part) {
                                Some(rest) => echo = rest.trim_start(),
                                None => self.rejected = Some(text.to_owned()),
                            }
                        }
                    }
                    if let Some(output) = text_output.as_deref_mut() {
                        output.write_all(text)?;
                        if byte[0] == b'\n' {
                            output.write_all(b"\n")?;
                        }
                        output.flush()?;
                    }
                }
                _ => {}
            }
        }
    }
}

#[derive(Debug)]
struct NoShellPrompt;

impl fmt::Display for NoShellPrompt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("No shell prompt. Log in on the device console first.")
    }
}

impl std::error::Error for NoShellPrompt {}

fn no_shell_prompt() -> io::Error {
    io::Error::other(NoShellPrompt)
}

/// Returns whether the start failed because no shell prompt showed.
pub fn is_no_shell_prompt(error: &io::Error) -> bool {
    error
        .get_ref()
        .is_some_and(|source| source.is::<NoShellPrompt>())
}

/// The error for a responder with another protocol version range. It names the
/// older side, so that the user knows what to update.
fn other_version(device_minimum: u8, device_maximum: u8) -> io::Error {
    let advice = if device_maximum < VERSION {
        "The device is older. Update the firmware of the device."
    } else {
        "This tool is older. Update this tool."
    };
    let device = if device_minimum == device_maximum {
        format!("version {device_minimum}")
    } else {
        format!("versions {device_minimum}-{device_maximum}")
    };
    invalid_data(format!(
        "The device uses {device} of the console protocol and this tool uses version {VERSION}. {advice}"
    ))
}

fn invalid_data(error: impl ToString) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error.to_string())
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, io::Cursor};

    use super::*;

    struct Transcript<'a> {
        input: Cursor<Vec<u8>>,
        output: &'a RefCell<Vec<u8>>,
    }

    impl Read for Transcript<'_> {
        fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
            self.input.read(bytes)
        }
    }

    impl Write for Transcript<'_> {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.output.borrow_mut().write(bytes)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn append_frame(output: &mut Vec<u8>, message: Message<'_>) {
        let mut line = [0; MAXIMUM_LINE];
        let length = console_protocol::encode_frame(&message, &mut line).unwrap();
        output.extend_from_slice(&line[..length]);
    }

    fn input(messages: &[Message<'_>]) -> Cursor<Vec<u8>> {
        let mut input =
            b"\r\nroot@xila:/$ \x1b7transfer serve\r\n\r\nconsole log on the same line ".to_vec();
        append_frame(
            &mut input,
            Message::Welcome {
                version: VERSION,
                privileged: true,
                maximum_data: MAXIMUM_DATA as u16,
                services: Services {
                    file_transfer: true,
                    debugging: true,
                },
            },
        );
        for &message in messages {
            append_frame(&mut input, message);
        }
        Cursor::new(input)
    }

    #[test]
    fn both_services_share_one_session() {
        let screenshot = Screenshot {
            width: 2,
            height: 1,
            format: PixelFormat::Rgb565,
        };
        let request = Message::Statistics { path: "/image" };
        let output = RefCell::new(Vec::new());
        let mut session = Session::start_on_console(Transcript {
            input: input(&[
                request, // The terminal can echo the outgoing request.
                Message::FileStatistics {
                    kind: EntryKind::File,
                    size: 12,
                },
                Message::DebugResponse(Response::Screenshot(screenshot)),
                Message::DebugResponse(Response::Data(&[1, 2, 3])),
                Message::DebugResponse(Response::Data(&[4])),
                Message::Done,
                Message::Done,
            ]),
            output: &output,
        })
        .unwrap();
        assert_eq!(
            session.services(),
            Services {
                file_transfer: true,
                debugging: true,
            }
        );
        assert!(session.privileged());
        assert_eq!(session.maximum_data(), MAXIMUM_DATA as u16);
        assert_eq!(
            session.statistics("/image").unwrap(),
            FileStatistics {
                kind: EntryKind::File,
                size: 12
            }
        );
        let mut pixels = Vec::new();
        assert_eq!(session.screenshot(&mut pixels).unwrap(), screenshot);
        assert_eq!(pixels, [1, 2, 3, 4]);
        session.finish().unwrap();

        let mut expected = b"\rtransfer serve\n".to_vec();
        append_frame(&mut expected, request);
        append_frame(&mut expected, Message::DebugRequest(Request::Screenshot));
        append_frame(&mut expected, Message::End);
        assert_eq!(*output.borrow(), expected);
    }

    #[test]
    fn start_on_console_returns_the_shell_error_before_a_later_frame() {
        for (echo, error) in [
            (
                "root@xila:/$ \x1b7transfer serve",
                "transfer: Device transfer is disabled. Run sudo transfer enable to allow it.",
            ),
            ("root@xila:/$ transfer serve", "Permission denied"),
            ("transfer serve", "Permission denied: transfer serve"),
        ] {
            let output = RefCell::new(Vec::new());
            // The first prompt fills its row: the shell adds a line feed.
            let mut transcript =
                format!("root@xila:/$ \x1b7\r\n{echo}\r\n{error}\r\n").into_bytes();
            transcript.extend(input(&[]).into_inner());
            let result = Session::start_on_console(Transcript {
                input: Cursor::new(transcript),
                output: &output,
            });
            assert_eq!(result.err().unwrap().to_string(), error);
            assert_eq!(*output.borrow(), b"\rtransfer serve\n\x03");
        }
    }

    #[test]
    fn start_on_console_accepts_a_log_line_before_the_greeting() {
        let frame = input(&[]).into_inner();
        let frame = &frame[frame
            .windows(3)
            .position(|window| window == b"~XC")
            .unwrap()..];
        for lines in [
            "transfer serve\r\n[debug] A log line\r\n",
            // The device logs before and in the echo of the command.
            "[debug] A log line\r\ntransfer serve\r\n",
            "trans[debug] A log line\r\nfer serve\r\n",
        ] {
            let output = RefCell::new(Vec::new());
            let mut bytes = format!("root@xila:/$ \x1b7{lines}").into_bytes();
            bytes.extend_from_slice(frame);
            let result = Session::start_on_console(Transcript {
                input: Cursor::new(bytes),
                output: &output,
            });
            assert!(result.is_ok(), "{lines:?}");
            assert_eq!(*output.borrow(), b"\rtransfer serve\n");
        }
    }

    #[test]
    fn start_on_console_reports_the_last_line_without_a_greeting() {
        let output = RefCell::new(Vec::new());
        // No prompt follows, and the stream ends before the greeting.
        let input =
            Cursor::new(b"root@xila:/$ transfer serve\r\nFirst line\r\nLast line\r\n".to_vec());
        let error = Session::start_on_console(Transcript {
            input,
            output: &output,
        })
        .err()
        .unwrap();
        assert_eq!(error.to_string(), "Last line");
        assert_eq!(*output.borrow(), b"\rtransfer serve\n\x03");
    }

    #[test]
    fn start_on_console_types_nothing_without_a_shell_prompt() {
        for prompt in [b"User name: ".as_slice(), b"Mot de passe : ", b"a$\r\n"] {
            let output = RefCell::new(Vec::new());
            let error = Session::start_on_console(Transcript {
                input: Cursor::new(prompt.to_vec()),
                output: &output,
            })
            .err()
            .unwrap();
            assert!(is_no_shell_prompt(&error));
            assert!(error.to_string().contains("Log in on the device console"));
            assert_eq!(*output.borrow(), b"\r");
        }
    }

    #[test]
    fn start_on_console_ignores_text_before_the_prompt() {
        let mut bytes = b"A log line\r\nPassword: \r\nUser name: ".to_vec();
        bytes.extend_from_slice(input(&[]).get_ref());
        let output = RefCell::new(Vec::new());
        let result = Session::start_on_console(Transcript {
            input: Cursor::new(bytes),
            output: &output,
        });
        assert!(result.is_ok());
        assert_eq!(*output.borrow(), b"\rtransfer serve\n");
    }

    #[test]
    fn start_on_console_accepts_an_echo_on_two_rows() {
        let input = input(&[]).into_inner();
        let frame = input
            .windows(3)
            .position(|window| window == b"~XC")
            .unwrap();
        for echo in ["transfe\r\r\nr serve", "transfer \r\r\nserve"] {
            let output = RefCell::new(Vec::new());
            let mut bytes = format!("root@xila:/a$ \x1b7{echo}\r\r\n").into_bytes();
            bytes.extend_from_slice(&input[frame..]);
            let result = Session::start_on_console(Transcript {
                input: Cursor::new(bytes),
                output: &output,
            });
            assert!(result.is_ok(), "{echo:?}");
        }
    }

    #[test]
    fn start_on_console_skips_frames_of_an_earlier_session() {
        let mut bytes = b"root@xila:/$ ".to_vec();
        append_frame(&mut bytes, Message::Done);
        append_frame(
            &mut bytes,
            Message::Failure {
                code: FailureCode::Failed,
                text: "An earlier session failed.",
            },
        );
        bytes.extend_from_slice(input(&[]).get_ref());
        let output = RefCell::new(Vec::new());
        let transcript = |bytes| Transcript {
            input: Cursor::new(bytes),
            output: &output,
        };
        assert!(Session::start_on_console(transcript(bytes.clone())).is_ok());
        assert!(Session::accept(transcript(bytes)).is_err());
    }

    #[cfg(feature = "file_transfer")]
    #[test]
    fn start_on_console_stops_at_the_timeout_without_a_shell_prompt() {
        struct Silent<'a>(&'a RefCell<Vec<u8>>);

        impl Read for Silent<'_> {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(io::ErrorKind::TimedOut.into())
            }
        }

        impl Write for Silent<'_> {
            fn write(&mut self, data: &[u8]) -> io::Result<usize> {
                self.0.borrow_mut().write(data)
            }

            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        let output = RefCell::new(Vec::new());
        let error = Session::start_on_console_with_transport(
            Silent(&output),
            TransportKind::Serial,
            Duration::from_millis(10),
        )
        .err()
        .unwrap();
        assert!(error.to_string().contains("Log in on the device console"));
        assert_eq!(*output.borrow(), b"\r");
    }

    #[test]
    fn an_unplugged_port_during_the_start_is_not_a_missing_shell_prompt() {
        struct Unplugged;

        impl Read for Unplugged {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(io::ErrorKind::NotFound.into())
            }
        }

        impl Write for Unplugged {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                Ok(bytes.len())
            }

            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        let error = Session::start_on_console(Unplugged).err().unwrap();
        assert!(!is_no_shell_prompt(&error));
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        assert!(!is_no_shell_prompt(&io::Error::other("other error")));
    }

    #[test]
    fn an_end_of_input_during_the_greeting_reports_a_closed_connection() {
        let output = RefCell::new(Vec::new());
        // The shell prompt shows, then the stream ends before the greeting.
        let input = Cursor::new(b"\r\nroot@xila:/$ \x1b7".to_vec());
        let error = Session::start_on_console(Transcript {
            input,
            output: &output,
        })
        .err()
        .unwrap();
        assert!(!is_no_shell_prompt(&error));
        assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
        assert!(error.to_string().contains("closed the connection"));
        assert_eq!(*output.borrow(), b"\rtransfer serve\n\x03");
    }

    #[cfg(feature = "file_transfer")]
    #[test]
    fn a_started_session_transfers_files_and_runs_programs() {
        use sha2::{Digest, Sha256};

        let output = RefCell::new(Vec::new());
        let mut input = input(&[
            Message::Entry {
                kind: EntryKind::File,
                size: 3,
                name: "file",
            },
            Message::Done,
            Message::Data { data: b"abc" },
            Message::DataEnd {
                algorithm: console_protocol::HashAlgorithm::Sha256,
                digest: Sha256::digest(b"abc").into(),
            },
            Message::Done,
            Message::Done,
        ]);
        input.get_mut().extend_from_slice(b"First line\nLast line");
        append_frame(input.get_mut(), Message::Exited { status: 7 });
        let mut session = Session::start_on_console_with_transport(
            Transcript {
                input,
                output: &output,
            },
            TransportKind::PseudoTerminal,
            Duration::from_secs(5),
        )
        .unwrap();
        let mut names = Vec::new();
        session
            .list("/", |name, _| {
                names.push(name.to_owned());
                Ok(())
            })
            .unwrap();
        assert_eq!(names, ["file"]);
        let mut file = Vec::new();
        assert_eq!(session.pull("/file", &mut file, |_| {}).unwrap(), 3);
        assert_eq!(file, b"abc");
        session.remove("/file").unwrap();
        let mut program_output = Vec::new();
        assert_eq!(
            session
                .run("program", &["argument"], &mut program_output)
                .unwrap(),
            7
        );
        assert_eq!(program_output, b"First line\nLast line");
        session.interrupt().unwrap();
        assert!(output.borrow().ends_with(&[console_protocol::INTERRUPT]));
    }

    #[cfg(feature = "file_transfer")]
    #[test]
    fn a_poll_timeout_does_not_end_the_session() {
        struct PollOnce<'a>(Transcript<'a>, bool);

        impl Read for PollOnce<'_> {
            fn read(&mut self, data: &mut [u8]) -> io::Result<usize> {
                if std::mem::take(&mut self.1) {
                    return Err(io::ErrorKind::TimedOut.into());
                }
                self.0.read(data)
            }
        }

        impl Write for PollOnce<'_> {
            fn write(&mut self, data: &[u8]) -> io::Result<usize> {
                self.0.write(data)
            }

            fn flush(&mut self) -> io::Result<()> {
                self.0.flush()
            }
        }

        let output = RefCell::new(Vec::new());
        let transcript = || Transcript {
            input: input(&[]),
            output: &output,
        };
        let session = Session::start_on_console_with_transport(
            PollOnce(transcript(), true),
            TransportKind::Serial,
            Duration::from_secs(5),
        );
        assert!(session.is_ok());
        let error = Session::start_on_console(PollOnce(transcript(), true))
            .err()
            .unwrap();
        assert!(is_no_shell_prompt(&error));
    }

    #[test]
    fn a_greeting_with_another_version_names_the_older_side() {
        for (version, advice) in [
            (
                VERSION - 1,
                "The device is older. Update the firmware of the device.",
            ),
            (VERSION + 1, "This tool is older. Update this tool."),
        ] {
            let output = RefCell::new(Vec::new());
            let mut bytes = Vec::new();
            append_frame(
                &mut bytes,
                Message::Welcome {
                    version,
                    privileged: false,
                    maximum_data: MAXIMUM_DATA as u16,
                    services: Services::default(),
                },
            );
            if version > VERSION {
                append_frame(
                    &mut bytes,
                    Message::UnsupportedVersion {
                        minimum_version: version,
                        maximum_version: version,
                    },
                );
            }
            let error = Session::accept(Transcript {
                input: Cursor::new(bytes),
                output: &output,
            })
            .err()
            .unwrap();
            assert_eq!(error.kind(), io::ErrorKind::InvalidData);
            assert_eq!(
                error.to_string(),
                format!(
                    "The device uses version {version} of the console protocol and this tool uses version {VERSION}. {advice}"
                )
            );
            // An older device cannot answer, so the tool sends nothing.
            let mut expected = Vec::new();
            if version > VERSION {
                append_frame(
                    &mut expected,
                    Message::Hello {
                        minimum_version: VERSION,
                        maximum_version: VERSION,
                    },
                );
            }
            assert_eq!(*output.borrow(), expected);
        }
    }

    #[test]
    fn a_newer_initial_greeting_negotiates_down_to_a_common_version() {
        let output = RefCell::new(Vec::new());
        let mut bytes = Vec::new();
        // A device with range 4-5 greets with 5, then answers 4 to Hello.
        for version in [VERSION + 1, VERSION] {
            append_frame(
                &mut bytes,
                Message::Welcome {
                    version,
                    privileged: true,
                    maximum_data: MAXIMUM_DATA as u16,
                    services: Services {
                        file_transfer: true,
                        debugging: false,
                    },
                },
            );
        }
        let session = Session::accept(Transcript {
            input: Cursor::new(bytes),
            output: &output,
        })
        .unwrap();
        assert!(session.privileged());
        let mut expected = Vec::new();
        append_frame(
            &mut expected,
            Message::Hello {
                minimum_version: VERSION,
                maximum_version: VERSION,
            },
        );
        assert_eq!(*output.borrow(), expected);

        // On start_on_console, the command path also negotiates and handles UnsupportedVersion.
        let output = RefCell::new(Vec::new());
        let mut bytes = b"root@xila:/$ transfer serve\r\n".to_vec();
        append_frame(
            &mut bytes,
            Message::Welcome {
                version: VERSION + 1,
                privileged: true,
                maximum_data: MAXIMUM_DATA as u16,
                services: Services::default(),
            },
        );
        append_frame(
            &mut bytes,
            Message::UnsupportedVersion {
                minimum_version: VERSION + 1,
                maximum_version: VERSION + 2,
            },
        );
        let error = Session::start_on_console(Transcript {
            input: Cursor::new(bytes),
            output: &output,
        })
        .err()
        .unwrap();
        assert_eq!(
            error.to_string(),
            format!(
                "The device uses versions {}-{} of the console protocol and this tool uses version {VERSION}. This tool is older. Update this tool.",
                VERSION + 1,
                VERSION + 2
            )
        );
    }

    #[test]
    fn a_silent_or_repeating_device_after_an_unknown_greeting_reports_the_seen_version() {
        let output = RefCell::new(Vec::new());
        let mut bytes = Vec::new();
        append_frame(
            &mut bytes,
            Message::Welcome {
                version: VERSION + 1,
                privileged: false,
                maximum_data: MAXIMUM_DATA as u16,
                services: Services::default(),
            },
        );
        let error = Session::accept(Transcript {
            input: Cursor::new(bytes),
            output: &output,
        })
        .err()
        .unwrap();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert_eq!(
            error.to_string(),
            format!(
                "The device uses version {} of the console protocol and this tool uses version {VERSION}. This tool is older. Update this tool.",
                VERSION + 1
            )
        );

        let output = RefCell::new(Vec::new());
        let mut bytes = Vec::new();
        for _ in 0..=MAXIMUM_SKIPPED_GREETINGS {
            append_frame(
                &mut bytes,
                Message::Welcome {
                    version: VERSION + 1,
                    privileged: false,
                    maximum_data: MAXIMUM_DATA as u16,
                    services: Services::default(),
                },
            );
        }
        let error = Session::accept(Transcript {
            input: Cursor::new(bytes),
            output: &output,
        })
        .err()
        .unwrap();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert_eq!(
            error.to_string(),
            format!(
                "The device uses version {} of the console protocol and this tool uses version {VERSION}. This tool is older. Update this tool.",
                VERSION + 1
            )
        );

        struct ThenTimeout<'a>(Transcript<'a>);
        impl Read for ThenTimeout<'_> {
            fn read(&mut self, data: &mut [u8]) -> io::Result<usize> {
                match self.0.read(data) {
                    Ok(0) => Err(io::ErrorKind::TimedOut.into()),
                    other => other,
                }
            }
        }
        impl Write for ThenTimeout<'_> {
            fn write(&mut self, data: &[u8]) -> io::Result<usize> {
                self.0.write(data)
            }
            fn flush(&mut self) -> io::Result<()> {
                self.0.flush()
            }
        }
        let output = RefCell::new(Vec::new());
        let mut bytes = Vec::new();
        append_frame(
            &mut bytes,
            Message::Welcome {
                version: VERSION + 1,
                privileged: false,
                maximum_data: MAXIMUM_DATA as u16,
                services: Services::default(),
            },
        );
        let error = Session::accept(ThenTimeout(Transcript {
            input: Cursor::new(bytes),
            output: &output,
        }))
        .err()
        .unwrap();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert_eq!(
            error.to_string(),
            format!(
                "The device uses version {} of the console protocol and this tool uses version {VERSION}. This tool is older. Update this tool.",
                VERSION + 1
            )
        );
    }

    #[cfg(feature = "file_transfer")]
    #[test]
    fn connect_waits_for_the_answer_after_a_newer_initial_greeting() {
        let output = RefCell::new(Vec::new());
        let mut bytes = Vec::new();
        for version in [VERSION + 1, VERSION] {
            append_frame(
                &mut bytes,
                Message::Welcome {
                    version,
                    privileged: true,
                    maximum_data: MAXIMUM_DATA as u16,
                    services: Services {
                        file_transfer: true,
                        debugging: false,
                    },
                },
            );
        }
        let session = Session::connect(
            Transcript {
                input: Cursor::new(bytes),
                output: &output,
            },
            TransportKind::Serial,
            Duration::from_secs(1),
        )
        .unwrap();
        assert!(session.privileged());
        // connect sends Hello once, not again after skipping the initial greeting.
        let mut expected = Vec::new();
        append_frame(
            &mut expected,
            Message::Hello {
                minimum_version: VERSION,
                maximum_version: VERSION,
            },
        );
        assert_eq!(*output.borrow(), expected);
    }

    #[test]
    fn accept_rejects_incompatible_greetings() {
        for message in [
            Message::Done,
            Message::Welcome {
                version: VERSION,
                privileged: false,
                maximum_data: MAXIMUM_DATA as u16 + 1,
                services: Services::default(),
            },
        ] {
            let output = RefCell::new(Vec::new());
            let mut bytes = Vec::new();
            append_frame(&mut bytes, message);
            let result = Session::accept(Transcript {
                input: Cursor::new(bytes),
                output: &output,
            });
            assert_eq!(result.err().unwrap().kind(), io::ErrorKind::InvalidData);
        }
    }

    #[test]
    fn a_session_sends_no_requests_for_unavailable_services() {
        let output = RefCell::new(Vec::new());
        let mut bytes = Vec::new();
        append_frame(
            &mut bytes,
            Message::Welcome {
                version: VERSION,
                privileged: false,
                maximum_data: MAXIMUM_DATA as u16,
                services: Services::default(),
            },
        );
        let mut session = Session::accept(Transcript {
            input: Cursor::new(bytes),
            output: &output,
        })
        .unwrap();

        assert_eq!(
            session.statistics("/image").unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
        assert_eq!(
            session.screenshot(&mut io::sink()).unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
        assert!(output.borrow().is_empty());
    }

    fn accept_responses<'a>(
        output: &'a RefCell<Vec<u8>>,
        messages: &[Message<'_>],
    ) -> Session<Transcript<'a>> {
        Session::accept(Transcript {
            input: input(messages),
            output,
        })
        .unwrap()
    }

    #[test]
    fn a_session_rejects_unexpected_responses() {
        let output = RefCell::new(Vec::new());
        let mut session = accept_responses(&output, &[Message::Done]);
        assert_eq!(
            session.statistics("/image").unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );

        let mut session = accept_responses(&output, &[Message::Done]);
        assert_eq!(
            session.screenshot(&mut io::sink()).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );

        let session = accept_responses(&output, &[Message::Exited { status: 0 }]);
        assert_eq!(
            session.finish().unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }

    #[test]
    fn a_session_reports_request_errors() {
        let output = RefCell::new(Vec::new());
        let mut session = accept_responses(&output, &[]);
        let path = "/".repeat(console_protocol::MAXIMUM_PATH + 1);
        assert_eq!(
            session.statistics(&path).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert!(output.borrow().is_empty());

        for (code, expected) in [
            (
                FailureCode::PermissionDenied,
                io::ErrorKind::PermissionDenied,
            ),
            (FailureCode::NotFound, io::ErrorKind::NotFound),
            (FailureCode::DigestMismatch, io::ErrorKind::InvalidData),
            (FailureCode::InvalidRequest, io::ErrorKind::Other),
        ] {
            let response = Message::Failure {
                code,
                text: "Cannot read this path.",
            };
            let mut session = accept_responses(&output, &[response]);
            assert_eq!(session.statistics("/image").unwrap_err().kind(), expected);
        }
    }

    #[cfg(feature = "file_transfer")]
    #[test]
    fn transfer_rejects_bad_requests_and_responses() {
        let output = RefCell::new(Vec::new());
        let bad_reply = || accept_responses(&output, &[Message::Exited { status: 0 }]);
        assert!(bad_reply().list("/image", |_, _| Ok(())).is_err());
        assert!(bad_reply().pull("/image", &mut io::sink(), |_| {}).is_err());
        assert!(bad_reply().remove("/image").is_err());
        let mut mismatch = accept_responses(
            &output,
            &[Message::DataEnd {
                algorithm: console_protocol::HashAlgorithm::Sha256,
                digest: [0; 32],
            }],
        );
        assert!(mismatch.pull("/image", &mut io::sink(), |_| {}).is_err());
        assert!(bad_reply().run("program", &[], &mut io::sink()).is_err());
        assert!(bad_reply().run("program", &[""], &mut io::sink()).is_err());

        let mut session = accept_responses(&output, &[]);
        session.transport_kind = TransportKind::Serial;
        let path = "/".repeat(console_protocol::MAXIMUM_PATH);
        assert_eq!(
            session.statistics(&path).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        session.response_timeout = Some(Duration::ZERO);
        assert_eq!(
            session.statistics("/image").unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
    }

    #[test]
    fn corrupted_frames_report_a_crc_error() {
        let output = RefCell::new(Vec::new());
        let mut bytes = input(&[]).into_inner();
        let start = bytes.len();
        append_frame(&mut bytes, Message::Done);
        // Change an encoded CRC byte without changing the message kind.
        bytes[start + 6] = if bytes[start + 6] == b'A' { b'B' } else { b'A' };
        let mut session = Session::accept(Transcript {
            input: Cursor::new(bytes),
            output: &output,
        })
        .unwrap();
        assert_eq!(
            session.statistics("/image").unwrap_err().to_string(),
            "The console frame failed its CRC check."
        );
    }

    #[cfg(feature = "file_transfer")]
    #[test]
    fn uploads_obey_the_transport_and_responder_chunk_limits() {
        use sha2::{Digest, Sha256};

        let content = [42; 1030];
        let path = "/data";
        for (transport, advertised, limit, content, mode) in [
            (TransportKind::Serial, 512, 176, &content[..], Some(0o755)),
            (TransportKind::PseudoTerminal, 512, 512, &content[..], None),
            (TransportKind::Serial, 64, 64, &content[..], Some(0)),
            (TransportKind::PseudoTerminal, 512, 512, &content[..0], None),
        ] {
            let digest = Sha256::digest(content).into();
            let mut replies = Vec::new();
            let welcome = Message::Welcome {
                version: VERSION,
                privileged: true,
                maximum_data: advertised,
                services: Services {
                    file_transfer: true,
                    debugging: false,
                },
            };
            append_frame(&mut replies, welcome);
            append_frame(&mut replies, welcome);
            for _ in 0..content.len().div_ceil(limit) + 2 {
                append_frame(&mut replies, Message::Done);
            }
            let output = RefCell::new(Vec::new());
            let mut session = Session::connect(
                Transcript {
                    input: Cursor::new(replies),
                    output: &output,
                },
                transport,
                Duration::from_secs(1),
            )
            .unwrap();

            let size = content.len() as u64;
            let mut acknowledged = 0;
            session
                .push(path, size, mode, &mut Cursor::new(content), |sent| {
                    acknowledged = sent
                })
                .unwrap();

            let mut expected = Vec::new();
            append_frame(
                &mut expected,
                Message::Hello {
                    minimum_version: VERSION,
                    maximum_version: VERSION,
                },
            );
            append_frame(
                &mut expected,
                Message::WriteBegin {
                    path,
                    size: content.len() as u64,
                    mode,
                },
            );
            for chunk in content.chunks(limit) {
                append_frame(&mut expected, Message::WriteData { data: chunk });
            }
            append_frame(
                &mut expected,
                Message::WriteEnd {
                    algorithm: console_protocol::HashAlgorithm::Sha256,
                    digest,
                },
            );
            assert_eq!(output.into_inner(), expected);
            assert_eq!(acknowledged, size);
            if transport == TransportKind::Serial {
                assert!(
                    expected
                        .split_inclusive(|&byte| byte == b'\n')
                        .all(|line| line.len() <= 256)
                );
            }
        }
    }

    #[test]
    fn screenshot_rejects_a_short_or_oversized_stream() {
        let screenshot = Screenshot {
            width: 1,
            height: 1,
            format: PixelFormat::Rgb565,
        };
        for data in [&[0][..], &[0; 3][..]] {
            let output = RefCell::new(Vec::new());
            let mut session = Session::accept(Transcript {
                input: input(&[
                    Message::DebugResponse(Response::Screenshot(screenshot)),
                    Message::DebugResponse(Response::Data(data)),
                    Message::Done,
                ]),
                output: &output,
            })
            .unwrap();
            assert_eq!(
                session.screenshot(&mut Vec::new()).unwrap_err().kind(),
                io::ErrorKind::InvalidData
            );
        }
    }
}
