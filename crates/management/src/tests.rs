use alloc::{borrow::ToOwned, format, string::String, vec, vec::Vec};
use core::{fmt::Debug, time::Duration};

use console::{EntryKind, Event, FailureCode, Options, Session, SessionState};
use console_protocol::{
    Event as Received, HashAlgorithm, LineDecoder, MAXIMUM_DATA, MAXIMUM_LINE, Message, Services,
    VERSION, encode_frame,
};

use sha2::{Digest, Sha256};

use super::*;

const RECORDS: &str = "/configuration/system/packages/installed";

/// A procedure, its session, and the board at the other end.
struct Board<T> {
    session: Session,
    procedure: Procedure<T>,
    result: Option<Result<T, Error>>,
    number: u8,
}

impl<T: Debug + PartialEq> Board<T> {
    fn new(procedure: Procedure<T>) -> Self {
        let mut session = Session::new(Options::default());
        session.open().unwrap();
        let mut board = Self {
            session,
            procedure,
            result: None,
            number: 0,
        };
        board.request();
        board.receive(&Message::Welcome {
            version: VERSION,
            state: SessionState::Privileged,
            maximum_data: MAXIMUM_DATA as u16,
            services: Services {
                file_transfer: true,
                debugging: false,
            },
        });
        assert!(matches!(
            board.session.next_event(),
            Some(Event::Completed(_))
        ));
        board.result = board.procedure.start(&mut board.session);
        board
    }

    /// The kind and the text of the request that the session sent.
    fn request(&mut self) -> String {
        self.session.advance(Duration::ZERO);
        let output = self.session.output().to_vec();
        self.session.written(output.len());
        let mut decoder = LineDecoder::new();
        for byte in output {
            if let Some(Received::Line {
                frame: Some(Ok(frame)),
                ..
            }) = decoder.push(byte)
            {
                self.number = frame.number;
                return match frame.message.unwrap() {
                    Message::List { path } => format!("list {path}"),
                    Message::Statistics { path } => format!("statistics {path}"),
                    Message::Read { path } => format!("read {path}"),
                    Message::Run { path, arguments } => {
                        format!("run {path} {}", arguments.replace('\0', " "))
                    }
                    _ => String::new(),
                };
            }
        }
        "nothing".to_owned()
    }

    #[track_caller]
    fn expect(&mut self, request: &str) {
        assert_eq!(self.result, None);
        assert_eq!(self.request(), request);
    }

    fn receive(&mut self, message: &Message<'_>) {
        let mut line = [0; MAXIMUM_LINE];
        let length = encode_frame(self.number, message, &mut line).unwrap();
        self.session.receive(&line[..length], Duration::ZERO);
    }

    fn answer(&mut self, messages: &[Message<'_>]) {
        for message in messages {
            self.receive(message);
        }
        while let Some(event) = self.session.next_event() {
            let answer = match event {
                Event::Completed(answer) => Ok(answer),
                Event::Failed(error) => Err(error),
                Event::Closed(error) => Err(error.unwrap_or(console::Error::Closed)),
                Event::Output(bytes) => {
                    self.procedure.output(&bytes);
                    continue;
                }
                _ => continue,
            };
            self.result = self.procedure.answer(&mut self.session, answer);
        }
    }

    fn answer_file(&mut self, name: &str, content: &str) {
        self.expect(&format!("statistics {RECORDS}/{name}"));
        self.answer(&[Message::FileStatistics {
            kind: EntryKind::File,
            size: content.len() as u64,
        }]);
        self.expect(&format!("read {RECORDS}/{name}"));
        self.answer(&[
            Message::Data {
                data: content.as_bytes(),
            },
            Message::DataEnd {
                algorithm: HashAlgorithm::Sha256,
                digest: Sha256::digest(content.as_bytes()).into(),
            },
        ]);
    }

    #[track_caller]
    fn expect_result(&mut self, result: Result<T, Error>) {
        assert_eq!(self.result.take(), Some(result));
        assert_eq!(self.request(), "nothing");
    }
}

fn entry(name: &str) -> Message<'_> {
    Message::Entry {
        kind: EntryKind::File,
        size: 1,
        name,
    }
}

fn failure(code: FailureCode) -> Message<'static> {
    Message::Failure { code, text: "Text" }
}

fn refused(code: FailureCode) -> Error {
    Error::Session(console::Error::Refused {
        code,
        text: "Text".into(),
    })
}

fn record(name: &str) -> String {
    let digest = "a".repeat(64);
    format!(
        r#"{{"format_version":3,"repository":null,"name":"{name}","version":"1.2.0","archive_sha256":"{digest}","package_key":null,"newer_field":true}}"#
    )
}

#[test]
fn the_applications_are_the_records_of_the_device() {
    let mut board = Board::new(applications());
    board.expect(&format!("list {RECORDS}"));
    board.answer(&[
        entry("org.example.second.json"),
        entry("org.example.first.json"),
        entry("org.example.removed.json"),
        entry("org.example.damaged.json"),
        entry("org.example.other.json"),
        // They are not records, and no path is made from them.
        entry("org.example.first.json.new"),
        entry("../../../wifi.json"),
        entry("..json"),
        entry(".json"),
        entry(""),
        Message::Done,
    ]);
    board.answer_file("org.example.second.json", &record("org.example.second"));
    board.answer_file("org.example.first.json", &record("org.example.first"));
    board.expect(&format!("statistics {RECORDS}/org.example.removed.json"));
    board.answer(&[failure(FailureCode::NotFound)]);
    board.answer_file("org.example.damaged.json", "{");
    // The record belongs to another package.
    board.answer_file("org.example.other.json", &record("org.example.first"));

    let applications = board.result.take().unwrap().unwrap();
    let found: Vec<_> = applications
        .iter()
        .map(|application| {
            let origin = application.origin.as_ref();
            (
                application.name.as_str(),
                origin.map(|origin| origin.version.as_str()),
            )
        })
        .collect();
    assert_eq!(
        found,
        [
            ("org.example.damaged", None),
            ("org.example.first", Some("1.2.0")),
            ("org.example.other", None),
            ("org.example.second", Some("1.2.0")),
        ]
    );
}

#[test]
fn a_device_without_a_package_directory_has_no_application() {
    let mut board = Board::new(applications());
    board.expect(&format!("list {RECORDS}"));
    board.answer(&[failure(FailureCode::NotFound)]);
    board.expect_result(Ok(vec![]));

    let mut board = Board::new(applications());
    board.expect(&format!("list {RECORDS}"));
    board.answer(&[failure(FailureCode::PermissionDenied)]);
    board.expect_result(Err(refused(FailureCode::PermissionDenied)));
}

#[test]
fn a_change_runs_the_command_of_the_device() {
    for (procedure, request) in [
        (
            remove("org.example.clock"),
            "run package remove org.example.clock",
        ),
        (recover(), "run package recover"),
    ] {
        let mut board = Board::new(procedure);
        board.expect(request);
        board.answer(&[
            Message::Done,
            Message::Data {
                data: b"Removed.\n",
            },
            Message::Exited {
                status: 0,
                output_size: 9,
            },
        ]);
        board.expect_result(Ok(()));
    }
}

#[test]
fn each_exit_status_has_its_problem() {
    for (status, problem) in [
        (1, Problem::Other),
        (2, Problem::StorageFull),
        (3, Problem::Busy),
        (4, Problem::Expired),
        (5, Problem::NotTrusted),
        (6, Problem::Incompatible),
        (7, Problem::ConsentNeeded),
        // A newer device, and a program that the device stopped.
        (8, Problem::Other),
        (-1, Problem::Other),
    ] {
        let mut board = Board::new(recover());
        board.expect("run package recover");
        board.answer(&[
            Message::Done,
            Message::Data {
                data: b"package: rea",
            },
            Message::Data { data: b"son\n" },
            Message::Exited {
                status,
                output_size: 16,
            },
        ]);
        board.expect_result(Err(Error::Package {
            problem,
            text: "package: reason".into(),
        }));
    }
}

/// The end of the output has the reason.
#[test]
fn a_program_cannot_fill_the_memory_of_the_host() {
    let mut board = Board::new(recover());
    board.expect("run package recover");
    board.answer(&[Message::Done]);
    for _ in 0..20 {
        board.answer(&[Message::Data { data: &[b'x'; 500] }]);
    }
    board.answer(&[
        Message::Data { data: b" reason" },
        Message::Exited {
            status: 1,
            output_size: 10_007,
        },
    ]);
    let Some(Err(Error::Package { text, .. })) = board.result else {
        panic!("the procedure did not fail");
    };
    assert_eq!(text.len(), 4096);
    assert!(text.ends_with("x reason"));
}

#[test]
fn a_name_that_is_not_a_package_sends_no_request() {
    for name in [
        "",
        "--all",
        "clock",
        "org.example.clock; reboot",
        "../org.example",
    ] {
        let mut board = Board::new(remove(name));
        board.expect_result(Err(Error::InvalidName));
    }
}

#[test]
fn a_firmware_without_the_command_is_not_supported() {
    let mut board = Board::new(recover());
    board.expect("run package recover");
    board.answer(&[failure(FailureCode::NotFound)]);
    board.expect_result(Err(Error::NotSupported));
}

#[test]
fn a_closed_session_ends_the_procedure() {
    let mut board = Board::new(applications());
    board.expect(&format!("list {RECORDS}"));
    board.answer(&[entry("org.example.first.json"), Message::Done]);
    board.expect(&format!("statistics {RECORDS}/org.example.first.json"));
    board.session.interrupt();
    board.answer(&[]);
    assert_eq!(
        board.result,
        Some(Err(Error::Session(console::Error::Closed)))
    );
}

/// The caller did not open the session.
#[test]
fn a_request_that_cannot_start_ends_the_procedure() {
    let mut session = Session::new(Options::default());
    assert_eq!(
        recover().start(&mut session),
        Some(Err(Error::Session(console::Error::Closed)))
    );
}
