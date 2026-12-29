use alloc::{borrow::ToOwned, format, string::String, vec, vec::Vec};
use core::{fmt::Debug, time::Duration};

use console::{EntryKind, Event, FailureCode, Options, Session, SessionState};
use console_protocol::{
    Event as Received, HashAlgorithm, LineDecoder, MAXIMUM_DATA, MAXIMUM_LINE, Message, Services,
    VERSION, encode_frame,
};

use sha2::{Digest, Sha256};

use super::*;

mod installation;
mod settings;

const RECORDS: &str = "/configuration/system/packages/installed";

/// A procedure, its session, and the board at the other end.
struct Board<T> {
    session: Session,
    procedure: Procedure<T>,
    result: Option<Result<T, Error>>,
    number: u8,
    /// Content of the last `WriteData`.
    data: Vec<u8>,
}

impl<T: Debug + PartialEq> Board<T> {
    fn new(procedure: Procedure<T>) -> Self {
        let mut board = Self::open(procedure);
        board.result = board.procedure.start(&mut board.session);
        board
    }

    fn open(procedure: Procedure<T>) -> Self {
        let mut session = Session::new(Options::default());
        session.open().unwrap();
        let mut board = Self {
            session,
            procedure,
            result: None,
            number: 0,
            data: Vec::new(),
        };
        board.request();
        board.receive(&welcome(SessionState::Privileged, true));
        assert!(matches!(
            board.session.next_event(),
            Some(Event::Completed(_))
        ));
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
                    Message::WriteBegin { path, size, mode } => match mode {
                        Some(mode) => format!("write {path} {size} {mode:o}"),
                        None => format!("write {path} {size}"),
                    },
                    Message::WriteData { data } => {
                        self.data = data.to_vec();
                        "data".to_owned()
                    }
                    Message::WriteEnd { .. } => "end".to_owned(),
                    Message::Remove { path } => format!("remove {path}"),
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
        self.advance(Duration::ZERO);
    }

    /// Give the events of the session at the time `now`.
    fn advance(&mut self, now: Duration) {
        self.session.advance(now);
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

    #[track_caller]
    fn answer_file(&mut self, name: &str, content: &str) {
        self.answer_path(&format!("{RECORDS}/{name}"), content);
    }

    #[track_caller]
    fn answer_path(&mut self, path: &str, content: &str) {
        self.expect(&format!("statistics {path}"));
        self.answer(&[Message::FileStatistics {
            kind: EntryKind::File,
            size: content.len() as u64,
        }]);
        self.expect(&format!("read {path}"));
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

    /// After `package recover`: no interrupted installation left files.
    #[track_caller]
    fn expect_no_files(&mut self) {
        self.expect("list /data/system/installation");
        self.answer(&[failure(FailureCode::NotFound)]);
    }

    #[track_caller]
    fn expect_lost(&mut self, error: console::Error) {
        assert_eq!(self.result.take(), Some(Err(Error::NoResult(error))));
    }

    #[track_caller]
    fn expect_result(&mut self, result: Result<T, Error>) {
        assert_eq!(self.result.take(), Some(result));
        assert_eq!(self.request(), "nothing");
        // A web page can call the procedure again.
        let answer = Err(console::Error::Closed);
        assert_eq!(self.procedure.answer(&mut self.session, answer), None);
        assert_eq!(self.procedure.start(&mut self.session), None);
    }
}

fn welcome(state: SessionState, file_transfer: bool) -> Message<'static> {
    Message::Welcome {
        version: VERSION,
        state,
        maximum_data: MAXIMUM_DATA as u16,
        services: Services {
            file_transfer,
            debugging: false,
        },
    }
}

fn entry(name: &str) -> Message<'_> {
    Message::Entry {
        kind: EntryKind::File,
        size: 1,
        name,
    }
}

fn report(text: &str) -> Report {
    Report {
        text: text.into(),
        is_complete: true,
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
        entry("org.example.first.json"),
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
    // The order of the device stays for equal names.
    board.answer_file("org.example.first.json", "{");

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
            ("org.example.first", None),
            ("org.example.other", None),
            ("org.example.second", Some("1.2.0")),
        ]
    );
}

/// A person must see the other applications, and can remove this one.
#[test]
fn a_record_that_cannot_be_read_does_not_hide_the_other_applications() {
    let mut board = Board::new(applications());
    board.expect(&format!("list {RECORDS}"));
    board.answer(&[
        entry("org.example.failed.json"),
        entry("org.example.invalid.json"),
        // The host does not read it.
        Message::Entry {
            kind: EntryKind::File,
            size: 8 * 1024 + 1,
            name: "org.example.large.json",
        },
        entry("org.example.valid.json"),
        Message::Done,
    ]);
    for (name, code) in [
        ("failed", FailureCode::Failed),
        ("invalid", FailureCode::InvalidRequest),
    ] {
        board.expect(&format!("statistics {RECORDS}/org.example.{name}.json"));
        board.answer(&[failure(code)]);
    }
    board.answer_file("org.example.valid.json", &record("org.example.valid"));
    let found: Vec<_> = board.result.take().unwrap().unwrap();
    let found: Vec<_> = found
        .iter()
        .map(|application| (&*application.name, application.origin.is_some()))
        .collect();
    assert_eq!(
        found,
        [
            ("org.example.failed", false),
            ("org.example.invalid", false),
            ("org.example.large", false),
            ("org.example.valid", true),
        ]
    );

    let mut board = Board::new(applications());
    board.expect(&format!("list {RECORDS}"));
    board.answer(&[entry("org.example.first.json"), Message::Done]);
    board.expect(&format!("statistics {RECORDS}/org.example.first.json"));
    board.answer(&[failure(FailureCode::PermissionDenied)]);
    board.expect_result(Err(refused(FailureCode::PermissionDenied)));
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
        if request.ends_with("recover") {
            board.expect_no_files();
        }
        board.expect_result(Ok(report("Removed.")));
    }
}

/// A web page converts each result to one type.
#[test]
fn a_converted_procedure_has_the_same_requests() {
    let mut board = Board::new(restart().map(|()| "Restarted"));
    board.expect("run command_line_shell -c reboot");
    board.answer(&[
        Message::Done,
        Message::Exited {
            status: 0,
            output_size: 0,
        },
    ]);
    board.expect_result(Ok("Restarted"));
}

/// The device sent more bytes than the session received.
#[test]
fn a_report_says_that_a_part_is_missing() {
    for (status, text, shown) in [
        (0, "Removed.", "Removed. (A part of the text is missing.)"),
        (
            1,
            "",
            "The operation failed. The device says: (The text is missing.)",
        ),
    ] {
        let mut board = Board::new(recover());
        board.expect("run package recover");
        board.answer(&[
            Message::Done,
            Message::Data {
                data: text.as_bytes(),
            },
            Message::Exited {
                status,
                output_size: 100,
            },
        ]);
        board.expect_no_files();
        let result = match board.result.take().unwrap() {
            Ok(report) => format!("{report}"),
            Err(error) => format!("{error}"),
        };
        assert_eq!(result, shown);
    }
}

#[test]
fn a_change_without_a_result_is_not_a_refusal() {
    let mut board = Board::new(recover());
    board.expect("run package recover");
    board.answer(&[Message::Done]);
    board.advance(Duration::from_secs(119));
    assert_eq!(board.result, None);
    board.advance(Duration::from_secs(120));
    board.expect_lost(console::Error::NoAnswer);

    // The session is over before the device says that it started the command.
    let mut board = Board::new(recover());
    board.expect("run package recover");
    board.session.interrupt();
    board.answer(&[]);
    board.expect_lost(console::Error::Closed);

    // The device did not start it.
    let mut board = Board::new(recover());
    board.expect("run package recover");
    board.answer(&[failure(FailureCode::Failed)]);
    board.expect_no_files();
    board.expect_result(Err(refused(FailureCode::Failed)));
}

/// After a pause, the first request waits for the answer that shows the status.
#[track_caller]
fn assert_status_first<T: Debug + PartialEq>(procedure: impl Fn() -> Procedure<T>) {
    for (state, file_transfer, error) in [
        (
            SessionState::SignInRequired,
            true,
            Some(console::Error::NotPermitted),
        ),
        (
            SessionState::Privileged,
            false,
            Some(console::Error::Unsupported),
        ),
        (SessionState::Privileged, true, None),
    ] {
        let mut board = Board::open(procedure());
        board.session.advance(Duration::from_secs(3));
        board.result = board.procedure.start(&mut board.session);
        // The greeting has no path.
        board.expect("");
        board.expect("nothing");
        board.answer(&[welcome(state, file_transfer)]);
        match error {
            Some(error) => board.expect_result(Err(Error::Session(error))),
            None => assert!(board.request().contains(' ')),
        }
    }
}

#[test]
fn an_operation_that_was_not_sent_is_not_permitted() {
    assert_status_first(applications);
    assert_status_first(|| remove("org.example.clock"));
    assert_status_first(recover);
    assert_status_first(installation::procedure);
    assert_status_first(crate::settings);
    assert_status_first(|| change_settings(settings::host_name("kitchen")));
    assert_status_first(|| set_wifi(settings::wifi("Open", None)));
    assert_status_first(restart);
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
        board.expect_no_files();
        board.expect_result(Err(Error::Package {
            problem,
            report: report("package: reason"),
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
    board.expect_no_files();
    let Some(Err(Error::Package { report, .. })) = board.result else {
        panic!("the procedure did not fail");
    };
    assert_eq!(report.text.len(), 4096);
    assert!(report.text.ends_with("x reason"));
    assert!(!report.is_complete);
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
    board.expect_no_files();
    board.expect_result(Err(Error::NotSupported("package")));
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

#[test]
fn each_error_has_its_own_text() {
    let refused = |problem| Error::Package {
        problem,
        report: report("reason"),
    };
    let mut texts: Vec<String> = [
        Error::InvalidName,
        Error::Session(console::Error::Closed),
        Error::NoResult(console::Error::Closed),
        Error::NotSupported("package"),
        refused(Problem::Other),
        refused(Problem::StorageFull),
        refused(Problem::Busy),
        refused(Problem::Expired),
        refused(Problem::NotTrusted),
        refused(Problem::Incompatible),
        refused(Problem::ConsentNeeded),
    ]
    .iter()
    .map(|error| format!("{error}"))
    .collect();
    assert_eq!(texts[1], format!("{}", console::Error::Closed));
    for text in &texts[4..] {
        assert!(text.ends_with(". The device says: reason"), "{text}");
    }
    let silent = Error::Package {
        problem: Problem::Other,
        report: report(""),
    };
    assert_eq!(format!("{silent}"), "The operation failed.");
    let count = texts.len();
    texts.sort();
    texts.dedup();
    assert_eq!(texts.len(), count);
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
