//! Host sessions for the Xila console protocol on an open byte stream.

use std::io::{self, BufReader, Read, Write};

pub use console_protocol::{
    EntryKind, Services,
    debugging::{PixelFormat, Screenshot},
};
use console_protocol::{
    Event, LineDecoder, MAXIMUM_DATA, MAXIMUM_LINE, Message, VERSION,
    debugging::{Request, Response},
};

const START_COMMAND: &str = "transfer serve";

/// Metadata for a device file system entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileStatistics {
    pub kind: EntryKind,
    pub size: u64,
}

/// A session with one request in progress at any given time.
///
/// The caller configures timeouts for the transport. If a method fails, close
/// the transport or start a fresh session before sending another request.
pub struct Session<Transport> {
    transport: BufReader<Transport>,
    decoder: LineDecoder,
    output: [u8; MAXIMUM_LINE],
    services: Services,
    privileged: bool,
    maximum_data: u16,
}

impl<Transport: Read + Write> Session<Transport> {
    /// Start the responder on an already authenticated shell.
    ///
    /// A complete text line from the shell before the greeting reports an
    /// error. Empty lines and echoes of the start command are ignored.
    pub fn start_on_console(mut transport: Transport) -> io::Result<Self> {
        writeln!(transport, "{START_COMMAND}")?;
        transport.flush()?;
        Self::accept_greeting(transport, Some(START_COMMAND))
    }

    /// Wait for the greeting on an already started transport.
    pub fn accept(transport: Transport) -> io::Result<Self> {
        Self::accept_greeting(transport, None)
    }

    fn accept_greeting(transport: Transport, command: Option<&str>) -> io::Result<Self> {
        let mut session = Self {
            transport: BufReader::new(transport),
            decoder: LineDecoder::new(),
            output: [0; MAXIMUM_LINE],
            services: Services::default(),
            privileged: false,
            maximum_data: 0,
        };
        (session.services, session.privileged, session.maximum_data) =
            session.receive(command, |message| match message {
                Message::Welcome {
                    version: VERSION,
                    privileged,
                    maximum_data,
                    services,
                } if (1..=MAXIMUM_DATA as u16).contains(&maximum_data) => {
                    Ok(Some((services, privileged, maximum_data)))
                }
                Message::Welcome { .. } => {
                    Err(invalid_data("Unsupported console protocol parameters."))
                }
                _ => Err(invalid_data("Expected the console greeting.")),
            })?;
        Ok(session)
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
        if !self.services.file_transfer {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "File transfer is unavailable.",
            ));
        }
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

    fn send(&mut self, message: Message<'_>) -> io::Result<()> {
        let length = console_protocol::encode_frame(&message, &mut self.output)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error.to_string()))?;
        let transport = self.transport.get_mut();
        transport.write_all(&self.output[..length])?;
        transport.flush()
    }

    fn receive<ResultValue>(
        &mut self,
        command: Option<&str>,
        mut receive: impl FnMut(Message<'_>) -> io::Result<Option<ResultValue>>,
    ) -> io::Result<ResultValue> {
        let mut byte = [0];
        loop {
            self.transport.read_exact(&mut byte)?;
            match self.decoder.push(byte[0]) {
                Some(Event::Line {
                    frame: Some(Ok(Message::Failure { code, text })),
                    ..
                }) => {
                    return Err(io::Error::other(format!("{code:?}: {text}")));
                }
                Some(Event::Line {
                    frame: Some(Ok(message)),
                    ..
                }) if !message.is_request() => {
                    if let Some(result) = receive(message)? {
                        return Ok(result);
                    }
                }
                Some(Event::Line { text, frame: None }) if byte[0] == b'\n' => {
                    if let Some(command) = command {
                        let text = String::from_utf8_lossy(text);
                        let text = text.trim();
                        let is_echo = text.strip_suffix(command).is_some_and(|prefix| {
                            let prefix = prefix.strip_suffix("\x1b7").unwrap_or(prefix);
                            prefix.is_empty() || prefix.ends_with("$ ")
                        });
                        if !text.is_empty() && !is_echo {
                            return Err(io::Error::other(text.to_owned()));
                        }
                    }
                }
                _ => {}
            }
        }
    }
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
            b"root@xila:/$ \x1b7transfer serve\r\n\r\nconsole log on the same line ".to_vec();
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

        let mut expected = b"transfer serve\n".to_vec();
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
            let mut transcript = format!("{echo}\r\n{error}\r\n").into_bytes();
            transcript.extend(input(&[]).into_inner());
            let result = Session::start_on_console(Transcript {
                input: Cursor::new(transcript),
                output: &output,
            });
            assert_eq!(result.err().unwrap().to_string(), error);
            assert_eq!(*output.borrow(), b"transfer serve\n");
        }
    }

    #[test]
    fn accept_rejects_incompatible_greetings() {
        for message in [
            Message::Done,
            Message::Welcome {
                version: VERSION - 1,
                privileged: false,
                maximum_data: MAXIMUM_DATA as u16,
                services: Services::default(),
            },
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

        let mut session = accept_responses(
            &output,
            &[Message::Failure {
                code: console_protocol::FailureCode::PermissionDenied,
                text: "Cannot read this path.",
            }],
        );
        assert_eq!(
            session.statistics("/image").unwrap_err().to_string(),
            "PermissionDenied: Cannot read this path."
        );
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
