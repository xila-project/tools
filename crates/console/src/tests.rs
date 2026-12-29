use base64::{Engine, engine::general_purpose::STANDARD};
use console_protocol::{
    FailureCode, HashAlgorithm, INTERRUPT, LineDecoder, MAXIMUM_DATA, MAXIMUM_LINE, Message,
    NO_REQUEST, VERSION,
    debugging::{Request, Response},
    encode_frame, property,
};
use sha2::{Digest, Sha256};
use std::{cell::Cell, time::Duration};

use super::*;

const SERVICES: Services = Services {
    file_transfer: true,
    debugging: true,
};

thread_local! {
    /// Frames that the session removed from its decoder.
    pub(crate) static ERASED_FRAMES: Cell<usize> = const { Cell::new(0) };
}

/// A session and the board at the other end of its connection.
struct Board {
    session: Session,
    decoder: LineDecoder,
    now: Duration,
    /// Number of the last request.
    number: u8,
}

fn welcome(state: SessionState) -> Message<'static> {
    let signed_in = matches!(state, SessionState::Unprivileged | SessionState::Privileged);
    Message::Welcome {
        version: VERSION,
        state,
        maximum_data: MAXIMUM_DATA as u16,
        services: if signed_in {
            SERVICES
        } else {
            Services::default()
        },
    }
}

fn line(number: u8, message: &Message<'_>) -> Vec<u8> {
    let mut line = [0; MAXIMUM_LINE];
    let length = encode_frame(number, message, &mut line).unwrap();
    line[..length].to_vec()
}

fn failure(code: FailureCode) -> Message<'static> {
    Message::Failure {
        code,
        text: "Reason.",
    }
}

fn refused(code: FailureCode) -> Error {
    Error::Refused {
        code,
        text: "Reason.".into(),
    }
}

fn data_end(content: &[u8]) -> Message<'static> {
    Message::DataEnd {
        algorithm: HashAlgorithm::Sha256,
        digest: Sha256::digest(content).into(),
    }
}

/// A password that exists only for the time of the test.
fn password(length: usize) -> String {
    let start = std::process::id() as usize;
    (0..length)
        .map(|index| char::from(b'a' + ((start + index) % 26) as u8))
        .collect()
}

impl Board {
    fn new(options: Options) -> Self {
        let mut session = Session::new(options);
        session.open().unwrap();
        session.advance(Duration::ZERO);
        Self {
            session,
            decoder: LineDecoder::new(),
            now: Duration::ZERO,
            number: 0,
        }
    }

    fn open(state: SessionState) -> Self {
        Self::open_with(state, Options::default())
    }

    fn open_with(state: SessionState, options: Options) -> Self {
        let mut board = Self::new(options);
        board.expect(operation::HELLO);
        board.answer(welcome(state));
        board.expect_status(state);
        board
    }

    /// The bytes of the session. The caller gives the time after each request.
    fn output(&mut self) -> Vec<u8> {
        self.session.advance(self.now);
        let output = self.session.output().to_vec();
        self.session.written(output.len());
        output
    }

    /// The session sent exactly this request.
    #[track_caller]
    fn expect(&mut self, message: Message<'_>) {
        let output = self.output();
        let (last, rest) = output.split_last().expect("the session sent nothing");
        for &byte in rest {
            assert_eq!(self.decoder.push(byte), None);
        }
        let Some(console_protocol::Event::Line {
            frame: Some(Ok(frame)),
            ..
        }) = self.decoder.push(*last)
        else {
            panic!("the session did not send one frame");
        };
        assert_eq!(frame.message, Ok(message));
        self.number = frame.number;
    }

    fn answer(&mut self, message: Message<'_>) {
        self.receive(&line(self.number, &message));
    }

    fn damaged_answer(&mut self, message: Message<'_>) {
        let mut line = line(self.number, &message);
        line[5] ^= 1;
        self.receive(&line);
    }

    fn receive(&mut self, bytes: &[u8]) {
        self.session.receive(bytes, self.now);
    }

    fn wait(&mut self, seconds: u64) {
        self.now += Duration::from_secs(seconds);
        self.session.advance(self.now);
    }

    #[track_caller]
    fn expect_event(&mut self, event: Event) {
        assert_eq!(self.session.next_event(), Some(event));
    }

    #[track_caller]
    fn expect_answer(&mut self, answer: Answer) {
        self.expect_event(Event::Completed(answer));
    }

    #[track_caller]
    fn expect_status(&mut self, state: SessionState) {
        self.expect_answer(Answer::Status(status(state)));
    }

    /// The session is closed, and it sent Control+C or nothing.
    #[track_caller]
    fn expect_close(&mut self, error: Option<Error>, interrupt: bool) {
        self.expect_event(Event::Closed(error));
        self.expect_silence();
        assert_eq!(
            self.output(),
            if interrupt { &[INTERRUPT][..] } else { &[] }
        );
        assert_eq!(self.session.next_deadline(), None);
        assert_eq!(self.session.status(), None);
        assert_eq!(self.session.describe(), Err(Error::Closed));
    }

    #[track_caller]
    fn expect_silence(&mut self) {
        assert_eq!(self.session.next_event(), None);
    }
}

fn status(state: SessionState) -> Status {
    let Message::Welcome { services, .. } = welcome(state) else {
        unreachable!()
    };
    Status { state, services }
}

#[test]
fn a_session_describes_the_board_and_signs_in() {
    let mut board = Board::open(SessionState::SignInRequired);
    board.session.describe().unwrap();
    board.expect(Message::Describe);
    for (identifier, value) in [
        (property::BOARD, "test-board"),
        (property::VERSION, "0.1.0"),
        (property::COMMIT, "0123abc"),
        (property::BUILD_DATE, "2026-12-28"),
        (property::TARGET, "test-target"),
        (property::FLASH_LAYOUT, "sha256:00"),
        (property::LOCALE, "fr"),
        (property::STORAGE_FORMAT, "1"),
        (property::USER_NAME, "root"),
        (property::STORAGE_SIZE, "4096"),
        (property::STORAGE_FREE, "1024"),
        (200, "of a newer board"),
    ] {
        board.answer(Message::Property { identifier, value });
    }
    board.answer(Message::Done);
    board.expect_answer(Answer::Identity(Box::new(Identity {
        board: Some("test-board".into()),
        version: Some("0.1.0".into()),
        commit: Some("0123abc".into()),
        build_date: Some("2026-12-28".into()),
        target: Some("test-target".into()),
        flash_layout: Some("sha256:00".into()),
        locale: Some("fr".into()),
        storage_format: Some(1),
        user_name: Some("root".into()),
        storage_size: Some(4096),
        storage_free: Some(1024),
    })));

    // An unknown number is not a number of a format.
    for value in ["", "one", "65536"] {
        board.session.describe().unwrap();
        board.expect(Message::Describe);
        let identifier = property::STORAGE_FORMAT;
        board.answer(Message::Property { identifier, value });
        board.answer(Message::Done);
        board.expect_answer(Answer::Identity(Box::default()));
    }

    let password = password(20);
    let authenticate = Message::Authenticate {
        user_name: "alice",
        password: console_protocol::Password(&password),
    };
    for (code, state) in [
        (Some(FailureCode::AuthenticationFailed), None),
        (None, Some(SessionState::Disabled)),
    ] {
        board
            .session
            .authenticate("alice", password.clone().into())
            .unwrap();
        // The password follows a `Hello` with an answer.
        board.expect(operation::HELLO);
        board.answer(welcome(SessionState::SignInRequired));
        board.expect(authenticate);
        if let Some(code) = code {
            board.answer(failure(code));
            board.expect_event(Event::Failed(refused(code)));
        }
        if let Some(state) = state {
            board.answer(welcome(state));
            board.expect_status(state);
        }
    }
    board.session.enable().unwrap();
    board.expect(Message::Enable);
    board.answer(welcome(SessionState::Privileged));
    board.expect_status(SessionState::Privileged);
    board.session.end().unwrap();
    board.expect(Message::End);
    board.answer(Message::Done);
    board.expect_close(None, false);
}

#[test]
fn the_first_account_needs_a_board_without_accounts() {
    let password = password(8);
    let mut board = Board::open(SessionState::AccountRequired);
    assert_eq!(
        board.session.authenticate("alice", password.clone().into()),
        Err(Error::NotPermitted)
    );
    board
        .session
        .create_first_account("alice", password.clone().into())
        .unwrap();
    board.expect(operation::HELLO);
    board.answer(welcome(SessionState::AccountRequired));
    board.expect(Message::CreateFirstAccount {
        user_name: "alice",
        password: console_protocol::Password(&password),
    });
    board.answer(welcome(SessionState::Privileged));
    board.expect_status(SessionState::Privileged);

    // The board could not read these passwords at its login prompt.
    let mut board = Board::open(SessionState::AccountRequired);
    for refused in [
        String::new(),
        format!("~XC{password}"),
        format!("{password}\t"),
        password.repeat(33),
    ] {
        assert_eq!(
            board.session.create_first_account("alice", refused.into()),
            Err(Error::InvalidPassword)
        );
    }
    assert_eq!(board.output(), b"");

    // Another person created the account before the request.
    let mut board = Board::open(SessionState::AccountRequired);
    board
        .session
        .create_first_account("alice", password.clone().into())
        .unwrap();
    board.expect(operation::HELLO);
    board.answer(welcome(SessionState::SignInRequired));
    board.expect_event(Event::Status(status(SessionState::SignInRequired)));
    board.expect_event(Event::Failed(Error::NotPermitted));
    assert_eq!(board.output(), b"");
}

#[test]
fn credentials_must_fit_in_a_frame() {
    let mut board = Board::open(SessionState::SignInRequired);
    let long = password(200);
    assert_eq!(
        board.session.authenticate("alice", long.clone().into()),
        Err(Error::CredentialsTooLong)
    );
    assert_eq!(board.output(), b"");
    let options = Options {
        frame_limit: FrameLimit::Long,
        ..Options::default()
    };
    let mut board = Board::open_with(SessionState::SignInRequired, options);
    board
        .session
        .authenticate("alice", long.clone().into())
        .unwrap();
}

/// Neither an error nor the debug text of an event shows the password, and the
/// session keeps no copy.
#[test]
fn a_password_does_not_stay_in_the_session() {
    let mut board = Board::open(SessionState::SignInRequired);
    board
        .session
        .authenticate("alice", password(20).into())
        .unwrap();
    board.expect(operation::HELLO);
    board.answer(welcome(SessionState::SignInRequired));
    let output = board.session.output().len();
    assert!(output > 20);
    let half = output / 2;
    let rest = board.session.output()[half..].to_vec();
    board.session.written(half);
    assert_eq!(board.session.output(), rest);
    board.session.written(output);
    assert_eq!(board.session.output(), b"");
    board.number += 1;
    board.answer(failure(FailureCode::AuthenticationFailed));
    // No repeat of the credentials after the answer.
    board.wait(3);
    board.expect(operation::HELLO);
}

#[test]
fn sent_bytes_are_overwritten() {
    for (count, rest) in [(0, 4), (3, 1), (4, 0), (5, 0)] {
        let mut bytes = [1, 2, 3, 4];
        assert_eq!(session::remove_start(&mut bytes, count), rest);
        assert_eq!(bytes[..rest], [1, 2, 3, 4][4 - rest..]);
        assert!(bytes[rest..].iter().all(|&byte| byte == 0));
    }
}

/// The terminal of a login prompt sends the frame back.
#[test]
fn a_returned_password_does_not_stay_in_the_decoder() {
    let mut board = Board::open(SessionState::SignInRequired);
    let password = password(20);
    let frame = line(
        9,
        &Message::Authenticate {
            user_name: "alice",
            password: console_protocol::Password(&password),
        },
    );
    let mut damaged = frame.clone();
    damaged[10] ^= 1;
    for frame in [frame, damaged] {
        let erased = ERASED_FRAMES.get();
        board.receive(&frame);
        board.expect_silence();
        assert_eq!(ERASED_FRAMES.get(), erased + 1);
    }
}

#[test]
fn a_password_has_the_first_line_only() {
    let text = password(8);
    for (length, line_break) in [(8, "\r\n"), (3, "\n"), (0, "\n"), (0, "\r\n")] {
        let line = &text[..length];
        let mut password = Password::from([line, &text].join(line_break));
        password.keep_first_line();
        assert!(password == Password::from(String::from(line)));
        assert_eq!(password.is_empty(), length == 0);
    }
    let mut password = Password::from(text.clone());
    password.keep_first_line();
    assert!(password == Password::from(text));
}

/// The prompt can be the text of a program or of a log line.
#[test]
fn a_shell_prompt_starts_the_responder_only_during_the_opening() {
    let mut board = Board::open(SessionState::Privileged);
    board.receive(b"root@xila:/$ ");
    assert_eq!(board.output(), b"");
    board.session.remove("/file").unwrap();
    board.expect(Message::Remove { path: "/file" });
    board.receive(b"\r\nroot@xila:/$ ");
    assert_eq!(board.output(), b"");
}

#[test]
fn the_state_and_the_services_limit_the_requests() {
    let mut board = Board::open(SessionState::SignInRequired);
    let session = &mut board.session;
    assert_eq!(session.check_ready(), Err(Error::NotPermitted));
    assert_eq!(session.enable(), Err(Error::NotPermitted));
    assert_eq!(session.list("/"), Err(Error::NotPermitted));
    assert_eq!(session.read("/file"), Err(Error::NotPermitted));
    assert_eq!(session.run("program", &[], None), Err(Error::NotPermitted));
    assert_eq!(session.screenshot(), Err(Error::NotPermitted));

    let mut board = Board::new(Options::default());
    board.expect(operation::HELLO);
    board.answer(Message::Welcome {
        version: VERSION,
        state: SessionState::Privileged,
        maximum_data: 64,
        services: Services::default(),
    });
    let session = &mut board.session;
    assert_eq!(session.check_ready(), Err(Error::Unsupported));
    assert_eq!(session.list("/"), Err(Error::Unsupported));
    assert_eq!(session.screenshot(), Err(Error::Unsupported));

    let mut board = Board::open(SessionState::Privileged);
    let session = &mut board.session;
    assert_eq!(
        session.authenticate("a", String::new().into()),
        Err(Error::NotPermitted)
    );
    let mode = Some(0o4755);
    assert_eq!(
        session.write("/file", vec![], mode),
        Err(Error::InvalidArgument)
    );
    for arguments in [&[""][..], &["a\0b"]] {
        assert_eq!(
            session.run("program", arguments, None),
            Err(Error::InvalidArgument)
        );
    }
    assert_eq!(session.list(&"a".repeat(200)), Err(Error::TooLong));
    assert_eq!(session.check_ready(), Ok(()));
    session.statistics("/file").unwrap();
    assert_eq!(session.check_ready(), Err(Error::Busy));
    assert_eq!(session.list("/"), Err(Error::Busy));
}

#[test]
fn a_file_is_written_in_frames_that_fit_the_connection() {
    for (frame_limit, block) in [(FrameLimit::Short, 176), (FrameLimit::Long, MAXIMUM_DATA)] {
        let options = Options {
            frame_limit,
            ..Options::default()
        };
        let mut board = Board::open_with(SessionState::Privileged, options);
        for content in [vec![], vec![7; 1190]] {
            board
                .session
                .write("/file", content.clone(), Some(0o640))
                .unwrap();
            board.expect(Message::WriteBegin {
                path: "/file",
                size: content.len() as u64,
                mode: Some(0o640),
            });
            board.answer(Message::Done);
            let mut written = 0;
            for data in content.chunks(block) {
                assert!(board.session.output().len() <= frame_limit_of(frame_limit));
                board.expect(Message::WriteData { data });
                board.expect_silence();
                board.answer(Message::Done);
                written += data.len() as u64;
                board.expect_event(Event::Progress(written));
            }
            board.expect(Message::WriteEnd {
                algorithm: HashAlgorithm::Sha256,
                digest: Sha256::digest(&content).into(),
            });
            board.answer(Message::Done);
            board.expect_answer(Answer::Done);
        }
    }
}

#[test]
fn a_file_is_written_in_frames_that_the_board_accepts() {
    let mut board = Board::new(Options::default());
    board.expect(operation::HELLO);
    board.answer(Message::Welcome {
        version: VERSION,
        state: SessionState::Privileged,
        maximum_data: 100,
        services: SERVICES,
    });
    board.expect_status(SessionState::Privileged);
    let content = vec![7; 150];
    board.session.write("/file", content.clone(), None).unwrap();
    board.expect(Message::WriteBegin {
        path: "/file",
        size: 150,
        mode: None,
    });
    for data in content.chunks(100) {
        board.answer(Message::Done);
        board.expect(Message::WriteData { data });
    }
}

fn frame_limit_of(limit: FrameLimit) -> usize {
    match limit {
        FrameLimit::Short => 256,
        FrameLimit::Long => MAXIMUM_LINE,
    }
}

impl Board {
    /// Accept the request for the size before a `Read`.
    #[track_caller]
    fn measure(&mut self, path: &str, size: u64) {
        self.expect(Message::Statistics { path });
        self.answer(Message::FileStatistics {
            kind: EntryKind::File,
            size,
        });
    }
}

#[test]
fn a_damaged_file_is_read_again() {
    let mut board = Board::open(SessionState::Unprivileged);
    board.session.read("/file").unwrap();
    board.measure("/file", 6);
    board.expect(Message::Read { path: "/file" });
    let old = board.number;
    board.answer(Message::Data { data: b"abc" });
    board.expect_event(Event::Progress(3));
    board.damaged_answer(Message::Data { data: b"def" });
    // The session waits for the end of the answer, and does not count the rest.
    board.answer(Message::Data { data: b"ghi" });
    board.expect_silence();
    assert_eq!(board.output(), b"");
    board.answer(data_end(b"abcdef"));
    board.expect(Message::Read { path: "/file" });
    assert_ne!(board.number, old);
    // A wrong digest.
    board.answer(Message::Data { data: b"abXdef" });
    board.expect_event(Event::Progress(6));
    board.answer(data_end(b"abcdef"));
    board.expect(Message::Read { path: "/file" });
    // A late frame of an earlier answer does not count.
    board.receive(&line(old, &Message::Data { data: b"late" }));
    board.answer(Message::Data { data: b"abcdef" });
    board.expect_event(Event::Progress(6));
    board.answer(data_end(b"abcdef"));
    board.expect_answer(Answer::Content(b"abcdef".to_vec()));

    board.session.list("/").unwrap();
    for _ in 0..3 {
        board.expect(Message::List { path: "/" });
        board.damaged_answer(Message::Done);
        // The last frame is lost.
        board.wait(3);
    }
    board.expect_event(Event::Failed(Error::Damaged));
    // The session stays open.
    board.expect(operation::HELLO);
}

/// Lost bytes can join two frames to a line that is too long.
#[test]
fn a_line_that_is_too_long_is_damage() {
    let mut board = Board::open(SessionState::Unprivileged);
    board.session.read("/file").unwrap();
    board.measure("/file", 512);
    board.expect(Message::Read { path: "/file" });
    let frame = line(board.number, &Message::Data { data: &[7; 512] });
    board.receive(&frame[..frame.len() - 1]);
    board.receive(&frame[1..]);
    board.answer(data_end(&[7; 512]));
    board.expect_silence();
    board.expect(Message::Read { path: "/file" });
}

/// The board can restart with other firmware during the answer.
#[test]
fn a_damaged_description_is_read_again_from_its_start() {
    let mut board = Board::open(SessionState::SignInRequired);
    board.session.describe().unwrap();
    let property = |identifier, value| Message::Property { identifier, value };
    board.expect(Message::Describe);
    board.answer(property(property::COMMIT, "0123abc"));
    board.damaged_answer(property(property::BOARD, "test-board"));
    board.answer(Message::Done);
    board.expect(Message::Describe);
    board.answer(property(property::BOARD, "test-board"));
    board.answer(Message::Done);
    board.expect_answer(Answer::Identity(Box::new(Identity {
        board: Some("test-board".into()),
        ..Identity::default()
    })));
}

#[test]
fn the_caller_limits_the_size_of_a_file() {
    let options = Options {
        maximum_size: 5,
        ..Options::default()
    };
    let mut board = Board::open_with(SessionState::Privileged, options);
    board.session.read("/file").unwrap();
    board.measure("/file", 6);
    board.expect_event(Event::Failed(Error::TooLarge));
    // A device file has no size.
    board.session.read("/device").unwrap();
    board.measure("/device", 0);
    board.expect(Message::Read { path: "/device" });
    board.answer(Message::Data { data: b"123456" });
    board.expect_close(Some(Error::TooLarge), true);

    let mut board = Board::open_with(SessionState::Privileged, options);
    board.session.screenshot().unwrap();
    board.expect(Message::DebugRequest(Request::Screenshot));
    board.answer(Message::DebugResponse(Response::Data(b"123456")));
    board.expect_close(Some(Error::TooLarge), true);
}

#[test]
fn a_list_and_the_statistics_have_their_values() {
    let mut board = Board::open(SessionState::Unprivileged);
    board.session.list("/").unwrap();
    board.expect(Message::List { path: "/" });
    board.answer(Message::Entry {
        kind: EntryKind::Directory,
        size: 0,
        name: "system",
    });
    board.answer(Message::Done);
    board.expect_answer(Answer::Entries(vec![Entry {
        name: "system".into(),
        statistics: FileStatistics {
            kind: EntryKind::Directory,
            size: 0,
        },
    }]));
    board.session.statistics("/missing").unwrap();
    board.expect(Message::Statistics { path: "/missing" });
    board.answer(failure(FailureCode::NotFound));
    board.expect_event(Event::Failed(refused(FailureCode::NotFound)));
    // The session accepts the next request.
    board.session.remove("/file").unwrap();
    board.expect(Message::Remove { path: "/file" });
    board.answer(Message::Done);
    board.expect_answer(Answer::Done);
}

#[test]
fn a_screenshot_must_have_all_its_pixels() {
    let format = Screenshot {
        width: 2,
        height: 1,
        format: PixelFormat::Rgb565,
    };
    let mut board = Board::open(SessionState::Privileged);
    board.session.screenshot().unwrap();
    for pixels in [&[1, 2][..], &[1, 2, 3, 4]] {
        board.expect(Message::DebugRequest(Request::Screenshot));
        board.answer(Message::DebugResponse(Response::Screenshot(format)));
        board.answer(Message::DebugResponse(Response::Data(pixels)));
        board.expect_event(Event::Progress(pixels.len() as u64));
        board.answer(Message::Done);
    }
    board.expect_answer(Answer::Screenshot(format, vec![1, 2, 3, 4]));
}

#[test]
fn a_program_gives_its_output_and_its_exit_status() {
    let mut board = Board::open(SessionState::Privileged);
    let run = Message::Run {
        path: "package",
        arguments: "list\0two words",
    };
    let silence = Duration::from_secs(20);
    // The first output also shows that the program started.
    for has_done in [true, false] {
        board
            .session
            .run("package", &["list", "two words"], Some(silence))
            .unwrap();
        board.expect(run);
        if has_done {
            board.answer(Message::Done);
        }
        board.receive(b"Log\r\n");
        board.answer(Message::Data { data: b"First\n" });
        board.answer(Message::Data { data: b"Last" });
        // No `Hello` and no repeat, which could start the program again.
        board.wait(15);
        assert_eq!(board.output(), b"");
        board.answer(Message::Exited {
            status: 7,
            output_size: 10,
        });
        board.expect_event(Event::Text(b"Log\n".to_vec()));
        board.expect_event(Event::Output(b"First\n".to_vec()));
        board.expect_event(Event::Output(b"Last".to_vec()));
        board.expect_answer(Answer::Exited {
            status: 7,
            is_output_complete: true,
        });
    }
    board.session.run("package", &[], Some(silence)).unwrap();
    board.expect(Message::Run {
        path: "package",
        arguments: "",
    });
    board.answer(Message::Done);
    board.wait(19);
    board.answer(Message::Data { data: b"Working\n" });
    board.wait(10);
    board.expect_event(Event::Output(b"Working\n".to_vec()));
    // The log can continue when the program does not.
    board.receive(b"Log\n");
    board.expect_event(Event::Text(b"Log\n".to_vec()));
    board.wait(9);
    board.expect_silence();
    board.wait(1);
    board.expect_close(Some(Error::NoAnswer), true);
}

/// The program ended well, and the person must know that its output has a gap.
#[test]
fn an_output_with_a_damaged_or_lost_frame_is_not_complete() {
    let mut board = Board::open(SessionState::Privileged);
    let first = Message::Data { data: b"First\n" };
    let send: [fn(&mut Board, Message); 4] = [
        Board::answer,
        Board::damaged_answer,
        |_, _| {},
        // The count starts again with each program.
        Board::answer,
    ];
    for (send, is_output_complete) in send.into_iter().zip([true, false, false, true]) {
        board.session.run("package", &[], None).unwrap();
        board.expect(Message::Run {
            path: "package",
            arguments: "",
        });
        board.answer(Message::Done);
        // A long log line is not output.
        board.receive(&[b'x'; 2 * MAXIMUM_LINE]);
        board.receive(b"\n");
        send(&mut board, first);
        board.answer(Message::Data { data: b"Last\n" });
        board.answer(Message::Exited {
            status: 0,
            output_size: 11,
        });
        if is_output_complete {
            board.expect_event(Event::Output(b"First\n".to_vec()));
        }
        board.expect_event(Event::Output(b"Last\n".to_vec()));
        board.expect_answer(Answer::Exited {
            status: 0,
            is_output_complete,
        });
    }
}

/// The board sends the last frame again, and does not start the program again.
#[test]
fn a_damaged_exit_status_is_sent_again() {
    let mut board = Board::open(SessionState::Privileged);
    let run = Message::Run {
        path: "package",
        arguments: "",
    };
    let exited = Message::Exited {
        status: 7,
        output_size: 4,
    };
    board.session.run("package", &[], None).unwrap();
    board.expect(run);
    let number = board.number;
    board.answer(Message::Done);
    // A frame after the damaged one shows that the program continues.
    board.damaged_answer(Message::Data { data: b"Lost" });
    board.wait(2);
    board.answer(Message::Data { data: b"Last" });
    board.expect_event(Event::Output(b"Last".to_vec()));
    board.wait(100);
    assert_eq!(board.output(), b"");

    for _ in 0..3 {
        board.damaged_answer(exited);
        assert_eq!(
            board.session.next_deadline(),
            Some(board.now + Duration::from_secs(3))
        );
        board.wait(3);
        board.expect(run);
        assert_eq!(board.number, number);
        // The program can still run: do not fill the input of the console.
        board.wait(100);
        assert_eq!(board.output(), b"");
    }
    board.answer(exited);
    board.expect_answer(Answer::Exited {
        status: 7,
        is_output_complete: true,
    });

    board.session.run("package", &[], None).unwrap();
    board.expect(run);
    board.answer(Message::Done);
    for _ in 0..3 {
        board.damaged_answer(exited);
        board.wait(3);
        board.expect(run);
    }
    board.damaged_answer(exited);
    board.wait(3);
    board.expect_close(Some(Error::Damaged), true);
}

/// An installation can be silent while another program writes to the console.
#[test]
fn damage_that_answers_no_repeat_does_not_stop_a_program() {
    let run = Message::Run {
        path: "package",
        arguments: "",
    };
    let limit = Some(Duration::from_secs(300));
    let mut board = Board::open(SessionState::Privileged);
    board.session.run("package", &[], limit).unwrap();
    board.expect(run);
    board.answer(Message::Done);
    for _ in 0..10 {
        board.wait(20);
        board.damaged_answer(Message::Data { data: b"Noise" });
        board.wait(3);
        board.expect(run);
        board.expect_silence();
    }
    // A long line of the log is no frame of the answer.
    for _ in 0..5 {
        board.receive(&[b'a'; 1000]);
        board.receive(b"\n");
        while let Some(event) = board.session.next_event() {
            assert!(matches!(event, Event::Text(_)));
        }
        board.wait(4);
        assert_eq!(board.output(), b"");
    }
    board.answer(Message::Exited {
        status: 0,
        output_size: 0,
    });
    board.expect_answer(Answer::Exited {
        status: 0,
        is_output_complete: true,
    });
}

/// The board does not read the repeats while the program runs.
#[test]
fn noise_does_not_fill_the_input_of_the_console() {
    let run = Message::Run {
        path: "package",
        arguments: "",
    };
    let exited = Message::Exited {
        status: 0,
        output_size: 4,
    };
    let noise = |board: &mut Board, expected: usize| {
        let mut repeats = 0;
        for _ in 0..85 {
            board.wait(4);
            board.damaged_answer(Message::Data { data: b"Noise" });
            board.wait(3);
            if repeats < expected {
                board.expect(run);
                repeats += 1;
            }
            assert_eq!(board.output(), b"");
        }
    };
    let limit = Some(Duration::from_secs(600));
    let mut board = Board::open(SessionState::Privileged);
    // The limit is for one request.
    for _ in 0..2 {
        board.session.run("package", &[], limit).unwrap();
        board.expect(run);
        board.answer(Message::Done);
        noise(&mut board, 10);
        // An answer in between does not permit more repeats.
        board.answer(Message::Data { data: b"Text" });
        board.expect_event(Event::Output(b"Text".to_vec()));
        noise(&mut board, 0);
        board.answer(exited);
        board.expect_answer(Answer::Exited {
            status: 0,
            is_output_complete: true,
        });
    }
    board.session.run("package", &[], limit).unwrap();
    board.expect(run);
    board.answer(Message::Done);
    noise(&mut board, 10);
    board.wait(5);
    board.expect_close(Some(Error::NoAnswer), true);
}

/// A responder that starts later does not know the number of the request.
#[test]
fn a_new_responder_does_not_start_the_program_again() {
    let mut board = Board::open(SessionState::Privileged);
    board.session.run("package", &[], None).unwrap();
    board.expect(Message::Run {
        path: "package",
        arguments: "",
    });
    board.answer(Message::Done);
    board.damaged_answer(Message::Data { data: b"Lost" });
    board.receive(&line(0, &welcome(SessionState::Privileged)));
    board.expect_close(Some(Error::NoAnswer), false);
}

/// The end of the answer can be lost without a damaged frame.
#[test]
fn an_answer_without_its_end_is_read_three_times() {
    let mut board = Board::open(SessionState::Privileged);
    let list = Message::List { path: "/" };
    let entry = Message::Entry {
        kind: EntryKind::File,
        size: 1,
        name: "name",
    };
    board.session.list("/").unwrap();
    for _ in 0..3 {
        board.expect(list);
        board.wait(1);
        board.answer(entry);
        board.wait(3);
    }
    board.expect_event(Event::Failed(Error::Damaged));
}

/// Each program can write such a frame to the console.
#[test]
fn a_damaged_frame_does_not_postpone_the_time_limit() {
    let mut board = Board::open(SessionState::Privileged);
    let limit = Duration::from_secs(10);
    board.session.run("server", &[], Some(limit)).unwrap();
    board.expect(Message::Run {
        path: "server",
        arguments: "",
    });
    board.answer(Message::Done);
    for _ in 0..9 {
        board.wait(1);
        board.damaged_answer(Message::Data { data: b"Output" });
        board.expect_silence();
    }
    board.wait(1);
    board.expect_close(Some(Error::NoAnswer), true);
}

/// A board cannot fill the memory of the host.
#[test]
fn a_list_has_a_largest_size() {
    let entry = Message::Entry {
        kind: EntryKind::File,
        size: 1,
        name: "name",
    };
    let list = Message::List { path: "/" };
    let maximum_size = 2 * (size_of::<Entry>() as u64 + 4);
    let options = Options {
        maximum_size,
        ..Options::default()
    };
    let mut board = Board::open_with(SessionState::Privileged, options);
    board.session.list("/").unwrap();
    board.expect(list);
    // The limit is for one answer, and not for each attempt together.
    board.answer(entry);
    board.damaged_answer(entry);
    board.answer(Message::Done);
    board.expect(list);
    board.answer(entry);
    board.answer(entry);
    board.expect_silence();
    board.answer(entry);
    board.expect_close(Some(Error::TooLarge), true);
}

/// A log line does not show that the board received the request.
#[test]
fn a_lost_run_ends_the_session() {
    let mut board = Board::open(SessionState::Privileged);
    board.session.run("server", &[], None).unwrap();
    board.expect(Message::Run {
        path: "server",
        arguments: "",
    });
    for _ in 0..2 {
        board.wait(4);
        board.receive(b"Log\n");
        board.expect_event(Event::Text(b"Log\n".to_vec()));
        board.expect_silence();
    }
    board.wait(2);
    board.expect_close(Some(Error::NoAnswer), true);
}

#[test]
fn a_program_can_be_silent_without_a_limit() {
    let mut board = Board::open(SessionState::Privileged);
    board.session.run("server", &[], None).unwrap();
    board.expect(Message::Run {
        path: "server",
        arguments: "",
    });
    assert!(board.session.next_deadline().is_some());
    board.answer(Message::Done);
    assert_eq!(board.session.next_deadline(), None);
    board.wait(100_000);
    board.expect_silence();
    board.session.interrupt();
    board.expect_close(None, true);
}

#[test]
fn a_lost_request_is_sent_again_with_its_number() {
    let mut board = Board::open(SessionState::Privileged);
    board.session.remove("/file").unwrap();
    let remove = Message::Remove { path: "/file" };
    board.expect(remove);
    let number = board.number;
    for _ in 0..3 {
        board.wait(2);
        assert_eq!(board.output(), b"");
        board.wait(1);
        board.expect(remove);
        assert_eq!(board.number, number);
    }
    board.wait(1);
    board.expect_close(Some(Error::NoAnswer), true);

    // Without an answer, a request with a long answer has the same time limit.
    let mut board = Board::open(SessionState::Privileged);
    board.session.list("/").unwrap();
    board.expect(Message::List { path: "/" });
    let number = board.number;
    board.wait(3);
    board.expect(Message::List { path: "/" });
    assert_eq!(board.number, number + 1);
    for seconds in [3, 3, 1] {
        board.wait(seconds);
    }
    board.expect_event(Event::Closed(Some(Error::NoAnswer)));
}

/// The computer slept, and the answer waits at the port.
#[test]
fn a_late_call_waits_for_the_answer_before_the_session_closes() {
    let mut board = Board::open(SessionState::Privileged);
    for answers in [true, false] {
        board
            .session
            .run("server", &[], Some(Duration::from_secs(20)))
            .unwrap();
        board.expect(Message::Run {
            path: "server",
            arguments: "",
        });
        board.answer(Message::Done);
        board.wait(1000);
        board.expect_silence();
        // The program can be silent for the complete limit again.
        assert_eq!(
            board.session.next_deadline(),
            Some(board.now + Duration::from_secs(20))
        );
        board.wait(19);
        board.expect_silence();
        if answers {
            // The program has the complete time limit again.
            board.answer(Message::Data { data: b"Working\n" });
            board.expect_event(Event::Output(b"Working\n".to_vec()));
            board.wait(19);
            board.answer(Message::Exited {
                status: 0,
                output_size: 8,
            });
            board.expect_answer(Answer::Exited {
                status: 0,
                is_output_complete: true,
            });
        }
    }
    // Each call is late in a page in the background. The session waits one time only.
    board.wait(60);
    board.expect_close(Some(Error::NoAnswer), true);

    // The board can have forgotten the session, so the request goes again.
    let mut board = Board::open(SessionState::Privileged);
    board.session.remove("/file").unwrap();
    board.expect(Message::Remove { path: "/file" });
    board.wait(1000);
    assert_eq!(board.output(), b"");
    board.wait(3);
    board.expect(Message::Remove { path: "/file" });
    board.answer(Message::Done);
    board.expect_answer(Answer::Done);
}

/// The device answers the request and its repeat.
#[test]
fn a_second_answer_has_no_effect() {
    let mut board = Board::open(SessionState::Privileged);
    board.session.remove("/file").unwrap();
    board.expect(Message::Remove { path: "/file" });
    board.wait(3);
    board.expect(Message::Remove { path: "/file" });
    board.answer(Message::Done);
    board.expect_answer(Answer::Done);
    board.answer(Message::Done);
    board.expect_silence();
    assert_eq!(board.output(), b"");
}

/// The caller sets its timer with this time.
#[test]
fn the_deadline_is_the_next_repeat_or_the_time_limit() {
    let seconds = |seconds| Some(Duration::from_secs(seconds));
    let mut board = Board::open(SessionState::Privileged);
    board.wait(2);
    board.session.remove("/file").unwrap();
    // The session does not know yet when the caller sends the request.
    assert_eq!(board.session.next_deadline(), seconds(2));
    for repeat in [5, 8, 11, 12] {
        board.expect(Message::Remove { path: "/file" });
        assert_eq!(board.session.next_deadline(), seconds(repeat));
        board.wait(if repeat < 12 { 3 } else { 1 });
    }
    board.expect_close(Some(Error::NoAnswer), true);
}

/// The repeat waits while the connection is slow.
#[test]
fn a_request_that_is_not_sent_yet_is_not_repeated() {
    let mut board = Board::open(SessionState::Privileged);
    board.session.remove("/file").unwrap();
    // The caller gives the time, but does not take the output.
    board.wait(0);
    for _ in 0..3 {
        board.wait(3);
    }
    board.expect(Message::Remove { path: "/file" });
}

#[test]
fn a_frame_with_another_number_is_not_an_answer() {
    let mut board = Board::open(SessionState::Privileged);
    board.session.remove("/file").unwrap();
    board.expect(Message::Remove { path: "/file" });
    let older = Message::Welcome {
        version: VERSION - 1,
        state: SessionState::SignInRequired,
        maximum_data: MAXIMUM_DATA as u16,
        services: Services::default(),
    };
    // They change nothing, and do not postpone the time limit.
    for _ in 0..9 {
        board.wait(1);
        for number in [NO_REQUEST, board.number - 1, board.number + 1] {
            for message in [Message::Done, older, welcome(SessionState::SignInRequired)] {
                board.receive(&line(number, &message));
            }
        }
        board.expect_silence();
    }
    board.wait(1);
    board.expect_event(Event::Closed(Some(Error::NoAnswer)));
}

#[test]
fn numbers_start_again_after_255() {
    let mut board = Board::open(SessionState::Privileged);
    for expected in (2..=255).chain(1..3) {
        board.session.remove("/file").unwrap();
        board.expect(Message::Remove { path: "/file" });
        assert_eq!(board.number, expected);
        board.answer(Message::Done);
        board.expect_answer(Answer::Done);
    }
}

#[test]
fn a_session_without_requests_stays_open() {
    let mut board = Board::open(SessionState::Privileged);
    assert_eq!(board.session.next_deadline(), Some(Duration::from_secs(3)));
    for _ in 0..4 {
        board.wait(3);
        board.expect(operation::HELLO);
        assert_ne!(board.session.last_answer(), Some(board.now));
        board.answer(welcome(SessionState::Privileged));
        assert_eq!(board.session.last_answer(), Some(board.now));
        board.expect_silence();
    }
    // A request waits for the answer to `Hello`.
    board.wait(3);
    board.expect(operation::HELLO);
    board.session.remove("/file").unwrap();
    assert_eq!(board.session.remove("/file"), Err(Error::Busy));
    assert_eq!(board.output(), b"");
    board.answer(welcome(SessionState::Privileged));
    board.expect(Message::Remove { path: "/file" });
    board.answer(Message::Done);
    board.expect_answer(Answer::Done);

    // The board restarted.
    board.wait(3);
    board.expect(operation::HELLO);
    board.session.remove("/file").unwrap();
    board.answer(welcome(SessionState::SignInRequired));
    board.expect_event(Event::Status(status(SessionState::SignInRequired)));
    board.expect_event(Event::Failed(Error::NotPermitted));
    board.wait(3);
    board.expect(operation::HELLO);
    for seconds in [3, 3, 3, 1] {
        board.wait(seconds);
    }
    board.expect_close(Some(Error::NoAnswer), true);
    // The page can try again.
    board.session.open().unwrap();
    board.expect(operation::HELLO);
}

#[test]
fn the_end_needs_no_answer() {
    let mut board = Board::open(SessionState::Privileged);
    board.session.end().unwrap();
    board.expect(Message::End);
    board.wait(3);
    board.expect_close(None, false);

    // The console then belongs to the prompt of the board.
    let mut board = Board::open(SessionState::Privileged);
    board.session.end().unwrap();
    board.expect(Message::End);
    let mut bytes = line(board.number, &Message::Done);
    bytes.extend(b"User name: \r\n");
    board.receive(&bytes);
    board.expect_close(None, false);
}

impl Board {
    /// A person is logged in, and the shell does not know the frame.
    fn start_in_shell(&mut self) {
        self.expect(operation::HELLO);
        self.receive(b"\r\nCommand not found\r\nroot@xila:/$ \x1b7");
        assert_eq!(self.output(), b"transfer serve\n");
        self.expect_event(Event::Text(b"\n".to_vec()));
        self.expect_event(Event::Text(b"Command not found\n".to_vec()));
    }
}

#[test]
fn a_logged_in_person_gives_the_rights() {
    let mut board = Board::new(Options::default());
    board.start_in_shell();
    board.receive(b"transfer serve\r\nLog on the same line ");
    board.receive(&line(NO_REQUEST, &welcome(SessionState::Privileged)));
    board.expect(operation::HELLO);
    board.answer(welcome(SessionState::Privileged));
    while let Some(event) = board.session.next_event() {
        if event == Event::Completed(Answer::Status(status(SessionState::Privileged))) {
            return;
        }
        assert!(matches!(event, Event::Text(_)), "{event:?}");
    }
    panic!("the session did not open");
}

#[test]
fn a_refused_start_gives_the_last_console_line() {
    // The shell can break the command into rows.
    for echo in ["transfer serve\r\n\r\n", "transfer\r\n serve\r\n"] {
        let mut board = Board::new(Options::default());
        board.start_in_shell();
        board.receive(echo.as_bytes());
        board.receive(b"transfer: Management is off.\r\nroot@xila:/$ ");
        let events: Vec<_> = std::iter::from_fn(|| board.session.next_event()).collect();
        assert_eq!(
            events.last(),
            Some(&Event::Closed(Some(Error::NotAvailable(
                "transfer: Management is off.".into()
            ))))
        );
        assert_eq!(board.output(), b"");
    }

    // The responder does not start, and the shell shows its prompt without a reason.
    let mut board = Board::new(Options::default());
    board.start_in_shell();
    board.receive(b"transfer serve\r\nroot@xila:/$ ");
    board.wait(9);
    board.expect_event(Event::Text(b"root@xila:/$ \x1b7transfer serve\n".to_vec()));
    board.wait(1);
    board.expect_close(Some(Error::NoAnswer), true);
}

#[test]
fn a_silent_board_receives_only_hello() {
    let mut board = Board::new(Options::default());
    board.receive(b"User name: ");
    for _ in 0..3 {
        board.expect(operation::HELLO);
        board.wait(3);
    }
    board.expect(operation::HELLO);
    board.wait(1);
    board.expect_close(Some(Error::NoAnswer), false);
}

#[test]
fn a_board_can_refuse_the_opening() {
    let mut board = Board::new(Options::default());
    board.expect(operation::HELLO);
    // Without the number of a request, only a greeting has a meaning.
    board.receive(&line(NO_REQUEST, &failure(FailureCode::Failed)));
    board.expect_silence();
    board.answer(failure(FailureCode::Failed));
    board.expect_close(Some(refused(FailureCode::Failed)), false);
}

/// A later version of the board can have more messages.
#[test]
fn an_unknown_message_is_not_an_answer() {
    let mut board = Board::open(SessionState::Privileged);
    board.session.remove("/file").unwrap();
    board.expect(Message::Remove { path: "/file" });
    let mut payload = vec![board.number, 0xff];
    payload.extend(console_protocol::crc32(&payload).to_le_bytes());
    board.receive(format!("~XC{}\n", STANDARD.encode(payload)).as_bytes());
    board.expect_silence();
    board.answer(Message::Done);
    board.expect_answer(Answer::Done);
}

#[test]
fn another_version_names_the_older_side() {
    let unsupported = |version| Message::UnsupportedVersion {
        minimum_version: version,
        maximum_version: version,
    };
    for (version, error) in [
        (VERSION - 1, Error::DeviceOlder),
        (VERSION + 1, Error::HostOlder),
    ] {
        let welcome = Message::Welcome {
            version,
            state: SessionState::SignInRequired,
            maximum_data: MAXIMUM_DATA as u16,
            services: Services::default(),
        };
        for answer in [unsupported(version), welcome] {
            let mut board = Board::new(Options::default());
            board.expect(operation::HELLO);
            board.answer(answer);
            board.expect_close(Some(error.clone()), false);
        }
    }
    // The greeting of version 4 has no number.
    let mut board = Board::new(Options::default());
    board.start_in_shell();
    let mut payload = vec![0x81, 4, 1, 0, 2, 1];
    payload.extend(console_protocol::crc32(&payload).to_le_bytes());
    let line = format!("~XC{}\n", STANDARD.encode(payload));
    board.receive(line.as_bytes());
    board.expect_event(Event::Text(b"root@xila:/$ \x1b7".to_vec()));
    board.expect_close(Some(Error::DeviceOlder), true);
}

#[test]
fn an_answer_to_another_request_ends_the_session() {
    let mut board = Board::open(SessionState::Privileged);
    board.session.remove("/file").unwrap();
    board.expect(Message::Remove { path: "/file" });
    // The terminal sends the request back.
    board.answer(Message::Remove { path: "/file" });
    board.expect_silence();
    board.answer(Message::Exited {
        status: 0,
        output_size: 0,
    });
    board.expect_close(Some(Error::Protocol), true);
}

#[test]
fn each_byte_can_arrive_alone() {
    let mut board = Board::open(SessionState::Privileged);
    board.session.read("/file").unwrap();
    board.measure("/file", 3);
    board.expect(Message::Read { path: "/file" });
    let mut answer = line(board.number, &Message::Data { data: b"abc" });
    answer.extend(line(board.number, &data_end(b"abc")));
    for byte in answer {
        board.receive(&[byte]);
    }
    board.expect_event(Event::Progress(3));
    board.expect_answer(Answer::Content(b"abc".to_vec()));
}

/// `xila device` shows these texts.
#[test]
fn each_error_tells_the_person_what_to_do() {
    for (error, text) in [
        (Error::Busy, "Another request is in progress."),
        (Error::Closed, "The session is closed."),
        (
            Error::NotPermitted,
            "The session does not permit this request.",
        ),
        (
            Error::InvalidArgument,
            "A path, a mode or an argument is not valid.",
        ),
        (
            Error::InvalidPassword,
            "A new password has 1 to 256 bytes and no control character, and does not start with `~XC`.",
        ),
        (
            Error::TooLong,
            "The request exceeds the frame limit. Use a shorter device path or fewer arguments.",
        ),
        (
            Error::CredentialsTooLong,
            "The user name and the password are too long for this connection. Log in on the device console.",
        ),
        // The device already names the problem of a sign-in.
        (refused(FailureCode::AuthenticationFailed), "Reason."),
        (
            refused(FailureCode::PermissionDenied),
            "Permission denied: Reason.",
        ),
        (refused(FailureCode::NotFound), "NotFound: Reason."),
        (
            Error::Damaged,
            "The data arrived with an error each time. Try another cable or port.",
        ),
        (Error::NoAnswer, "The device did not send a response."),
        (
            Error::TooLarge,
            "The file is larger than the limit of this session.",
        ),
        (
            Error::Unsupported,
            "The firmware of the device does not have this service.",
        ),
        (
            Error::DeviceOlder,
            "The device uses an older version of the console protocol. Update its firmware.",
        ),
        (
            Error::HostOlder,
            "The device uses a newer version of the console protocol. Update this tool.",
        ),
        (
            Error::NotAvailable("Management is off.".into()),
            "Management is off.",
        ),
        (
            Error::Protocol,
            "The device sent an answer that does not belong to the request.",
        ),
    ] {
        assert_eq!(error.to_string(), text);
    }
}
