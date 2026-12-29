#![cfg(all(target_os = "linux", feature = "device_transfer"))]

use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    os::{fd::AsRawFd, unix::fs::PermissionsExt},
    process::{Child, Command, Output, Stdio},
    thread,
    time::Duration,
};

use base64::{Engine, engine::general_purpose::STANDARD};
use console_protocol::{
    EntryKind, Event, FailureCode, HashAlgorithm, LineDecoder, MAXIMUM_DATA, MAXIMUM_LINE, Message,
    NO_REQUEST, Password, Services, SessionState, VERSION, encode_frame, property,
};
use serialport::{SerialPort, TTYPort};
use sha2::{Digest, Sha256};

const REMOTE: &str = "/temporary/test.bin";
const HELLO: Message<'static> = Message::Hello {
    minimum_version: VERSION,
    maximum_version: VERSION,
};

fn welcome(state: SessionState) -> Message<'static> {
    Message::Welcome {
        version: VERSION,
        state,
        maximum_data: MAXIMUM_DATA as u16,
        services: Services {
            file_transfer: matches!(state, SessionState::Privileged | SessionState::Unprivileged),
            debugging: false,
        },
    }
}

struct Responder {
    port: BufReader<TTYPort>,
    decoder: LineDecoder,
    /// Number of the last request.
    number: u8,
}

impl Responder {
    fn send(&mut self, message: Message<'_>) {
        self.send_numbered(self.number, message);
    }

    fn send_numbered(&mut self, number: u8, message: Message<'_>) {
        let mut line = [0; MAXIMUM_LINE];
        let length = encode_frame(number, &message, &mut line).unwrap();
        self.port.get_mut().write_all(&line[..length]).unwrap();
    }

    fn expect(&mut self, message: Message<'_>) {
        let mut byte = [0];
        loop {
            self.port.read_exact(&mut byte).unwrap();
            if let Some(Event::Line {
                frame: Some(frame), ..
            }) = self.decoder.push(byte[0])
            {
                let frame = frame.unwrap();
                assert_eq!(frame.message, Ok(message));
                self.number = frame.number;
                return;
            }
        }
    }

    /// The program and the arguments of the next request, with a space between them.
    fn receive_run(&mut self) -> String {
        let mut byte = [0];
        loop {
            self.port.read_exact(&mut byte).unwrap();
            if let Some(Event::Line {
                frame: Some(frame), ..
            }) = self.decoder.push(byte[0])
            {
                let frame = frame.unwrap();
                self.number = frame.number;
                let Ok(Message::Run { path, arguments }) = frame.message else {
                    panic!("{:?} does not start a program", frame.message);
                };
                return format!("{path} {}", arguments.replace('\0', " "));
            }
        }
    }

    fn interrupt(&mut self) {
        let mut byte = [0];
        self.port.read_exact(&mut byte).unwrap();
        assert_eq!(byte, [console_protocol::INTERRUPT]);
    }

    fn text(&mut self, text: &[u8]) {
        self.port.get_mut().write_all(text).unwrap();
    }

    fn expect_line(&mut self, expected: &str) {
        let mut line = String::new();
        self.port.read_line(&mut line).unwrap();
        assert_eq!(line, expected);
    }

    /// A person is logged in: the shell does not know the frame, and shows its
    /// prompt again.
    fn expect_start(&mut self) {
        self.expect(HELLO);
        self.text(b"\r\ntester@xila:/$ \x1b7");
        self.expect_line("transfer serve\n");
    }

    fn greet(&mut self) {
        self.expect_start();
        self.text(b"transfer serve\r\nConsole log ");
        self.send_numbered(NO_REQUEST, welcome(SessionState::Privileged));
        self.expect(HELLO);
        self.send(welcome(SessionState::Privileged));
    }

    /// Nobody is logged in: the board answers at its login prompt.
    fn greet_at_login(&mut self, state: SessionState) {
        self.expect(HELLO);
        self.send(welcome(state));
    }

    /// The host asks for the size before it reads a file.
    fn expect_read(&mut self, size: usize) {
        self.expect(Message::Statistics { path: REMOTE });
        self.send(Message::FileStatistics {
            kind: EntryKind::File,
            size: size as u64,
        });
        self.expect(Message::Read { path: REMOTE });
    }

    /// `push` asks about its destination, and nothing has this path.
    fn expect_missing(&mut self) {
        self.expect_missing_path(REMOTE);
    }

    fn expect_missing_path(&mut self, path: &str) {
        self.expect(Message::Statistics { path });
        self.send(Message::Failure {
            code: FailureCode::NotFound,
            text: "No such file or directory.",
        });
    }

    fn expect_directory(&mut self, path: &str) {
        self.expect(Message::Statistics { path });
        self.send(Message::FileStatistics {
            kind: EntryKind::Directory,
            size: 0,
        });
    }

    /// The host runs `mkdir` in the shell, which writes `text`.
    fn expect_creation(&mut self, path: &str, text: &[u8], status: i32) {
        self.expect_missing_path(path);
        self.expect(Message::Run {
            path: "command_line_shell",
            arguments: &format!("-c\0mkdir {path}"),
        });
        self.send(Message::Done);
        if !text.is_empty() {
            self.send(Message::Data { data: text });
        }
        self.send(Message::Exited {
            status,
            output_size: text.len() as u32,
        });
    }

    fn expect_upload(&mut self, path: &str, data: &[u8]) {
        self.expect_missing_path(path);
        self.expect(Message::WriteBegin {
            path,
            size: data.len() as u64,
            mode: Some(0o640),
        });
        self.send(Message::Done);
        self.expect(Message::WriteData { data });
        self.send(Message::Done);
        let digest = Sha256::digest(data).into();
        self.expect(Message::WriteEnd {
            algorithm: HashAlgorithm::Sha256,
            digest,
        });
        self.send(Message::Done);
    }

    fn end(&mut self) {
        self.expect(Message::End);
        self.send(Message::Done);
    }
}

fn pseudo_terminal() -> (Responder, TTYPort, String) {
    let (mut controller, terminal) = TTYPort::pair().unwrap();
    controller.set_timeout(Duration::from_secs(10)).unwrap();
    let name = terminal.name().unwrap();
    let responder = Responder {
        port: BufReader::new(controller),
        decoder: LineDecoder::new(),
        number: 0,
    };
    (responder, terminal, name)
}

fn terminal_settings(terminal: &TTYPort) -> libc::termios {
    // SAFETY: the structure is plain data and the descriptor is open.
    let mut settings = unsafe { std::mem::zeroed::<libc::termios>() };
    assert_eq!(
        unsafe { libc::tcgetattr(terminal.as_raw_fd(), &mut settings) },
        0
    );
    settings
}

fn device_command(port: &str, arguments: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_xila"));
    command.args([
        "device",
        "--port",
        port,
        "--pseudo-terminal",
        "--timeout",
        "2",
    ]);
    command.args(arguments);
    command
}

fn device(port: &str, arguments: &[&str]) -> Output {
    device_command(port, arguments).output().unwrap()
}

fn successful(output: Output) -> Output {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

#[test]
fn the_command_line_uses_the_console_protocol() {
    let scratch = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let local = scratch.path().join("source");
    let downloaded = scratch.path().join("download");
    let contents: Vec<_> = (0..1190).map(|value| value as u8).collect();
    fs::write(&local, &contents).unwrap();
    // The set-user-identifier bit must not reach the device.
    fs::set_permissions(&local, fs::Permissions::from_mode(0o4750)).unwrap();

    let (mut responder, _terminal, port) = pseudo_terminal();
    thread::scope(|scope| {
        let content = &contents;
        let worker = scope.spawn(move || {
            responder.greet();
            responder.expect_missing();
            responder.expect(Message::WriteBegin {
                path: REMOTE,
                size: content.len() as u64,
                mode: Some(0o750),
            });
            responder.send(Message::Done);
            for chunk in content.chunks(MAXIMUM_DATA) {
                responder.expect(Message::WriteData { data: chunk });
                responder.send(Message::Done);
            }
            let digest = Sha256::digest(content).into();
            responder.expect(Message::WriteEnd {
                algorithm: HashAlgorithm::Sha256,
                digest,
            });
            responder.send(Message::Done);
            responder.end();

            responder.greet();
            responder.expect_read(content.len());
            for chunk in content.chunks(MAXIMUM_DATA) {
                responder.send(Message::Data { data: chunk });
            }
            responder.send(Message::DataEnd {
                algorithm: HashAlgorithm::Sha256,
                digest,
            });
            responder.end();

            responder.greet();
            responder.expect(Message::List { path: "/temporary" });
            responder.send(Message::Entry {
                kind: EntryKind::File,
                size: content.len() as u64,
                name: "test.bin",
            });
            responder.send(Message::Done);
            responder.end();

            responder.greet();
            responder.expect(Message::Statistics { path: REMOTE });
            responder.send(Message::FileStatistics {
                kind: EntryKind::File,
                size: content.len() as u64,
            });
            responder.end();

            responder.greet();
            responder.expect(Message::Run {
                path: "package",
                arguments: "list\0--example\0two words",
            });
            responder.text(b"Log line\r\n");
            responder.send(Message::Done);
            for _ in 0..3 {
                thread::sleep(Duration::from_millis(800));
                responder.send(Message::Data { data: b"Working\n" });
            }
            responder.send(Message::Data { data: b"Last line" });
            responder.send(Message::Exited {
                status: 7,
                output_size: 33,
            });
            responder.end();

            responder.greet();
            responder.expect(Message::Remove { path: REMOTE });
            responder.send(Message::Done);
            responder.end();

            responder.greet();
            responder.expect(Message::WriteBegin {
                path: REMOTE,
                size: content.len() as u64,
                mode: Some(0o600),
            });
            responder.send(Message::Failure {
                code: FailureCode::Failed,
                text: "Stop after the request.",
            });
            responder.interrupt();

            // An existing file keeps its bits, also after a pull.
            for _ in 0..2 {
                responder.greet();
                responder.expect(Message::Statistics { path: REMOTE });
                responder.send(Message::FileStatistics {
                    kind: EntryKind::File,
                    size: content.len() as u64,
                });
                responder.expect(Message::WriteBegin {
                    path: REMOTE,
                    size: content.len() as u64,
                    mode: None,
                });
                responder.send(Message::Failure {
                    code: FailureCode::Failed,
                    text: "Stop after the request.",
                });
                responder.interrupt();
            }
            responder
        });

        let output = successful(device(&port, &["push", local.to_str().unwrap(), REMOTE]));
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("Uploaded and verified 1190 bytes")
        );
        let download = ["pull", REMOTE, downloaded.to_str().unwrap()];
        successful(device(&port, &download));
        assert_eq!(fs::read(&downloaded).unwrap(), contents);
        let output = successful(device(&port, &["list", "/temporary"]));
        assert_eq!(output.stdout, b"File\t1190\t\"test.bin\"\n");
        let output = successful(device(&port, &["metadata", REMOTE]));
        assert_eq!(output.stdout, b"File\t1190\n");
        let output = device(
            &port,
            &["run", "package", "--", "list", "--example", "two words"],
        );
        assert!(!output.status.success());
        assert_eq!(output.stdout, b"Working\nWorking\nWorking\nLast line");
        let errors = String::from_utf8_lossy(&output.stderr);
        assert!(errors.contains("Log line\n") && errors.contains("exited with status 7"));
        successful(device(&port, &["remove", REMOTE]));
        let source = local.to_str().unwrap();
        failed(
            device(&port, &["push", "--mode", "600", source, REMOTE]),
            "Stop after the request.",
        );
        // The pulled file has mode 600. It must not reach the existing file.
        let pulled = fs::metadata(&downloaded).unwrap().permissions().mode();
        assert_eq!(pulled & 0o777, 0o600);
        for source in [source, downloaded.to_str().unwrap()] {
            failed(
                device(&port, &["push", source, REMOTE]),
                "Stop after the request.",
            );
        }
        worker.join().unwrap();
    });
}

#[test]
fn push_directory_creates_the_missing_directories_before_the_files() {
    let scratch = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let source = scratch.path().join("registry");
    fs::create_dir_all(source.join("packages/dev")).unwrap();
    for (name, data) in [("root.json", "root"), ("packages/dev/1.0.0.json", "entry")] {
        let path = source.join(name);
        fs::write(&path, data).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
    }
    let (mut responder, _terminal, port) = pseudo_terminal();
    let push = [
        "push-directory",
        source.to_str().unwrap(),
        "/temporary/registry",
    ];
    thread::scope(|scope| {
        let worker = scope.spawn(move || {
            responder.greet();
            responder.expect_creation("/temporary/registry", b"", 0);
            // An earlier copy created this directory.
            responder.expect_directory("/temporary/registry/packages");
            responder.expect_creation("/temporary/registry/packages/dev", b"", 0);
            responder.expect_upload("/temporary/registry/packages/dev/1.0.0.json", b"entry");
            responder.expect_upload("/temporary/registry/root.json", b"root");
            responder.end();

            // Without a directory, the host sends no file.
            responder.greet();
            responder.expect_creation("/temporary/registry", b"Permission denied\n", 1);
            responder.interrupt();

            responder.greet();
            responder.expect(Message::Statistics {
                path: "/temporary/registry",
            });
            responder.send(Message::FileStatistics {
                kind: EntryKind::File,
                size: 1,
            });
            responder.interrupt();

            responder.greet();
            responder.expect(Message::Statistics {
                path: "/temporary/registry",
            });
            responder.send(Message::Failure {
                code: FailureCode::PermissionDenied,
                text: "The directory is private.",
            });
            responder.interrupt();
            responder
        });
        successful(device(&port, &push));
        let output = device(&port, &push);
        assert!(String::from_utf8_lossy(&output.stderr).contains("Permission denied"));
        failed(output, "cannot create the directory /temporary/registry");
        failed(device(&port, &push), "is not a directory");
        failed(device(&port, &push), "The directory is private.");
        worker.join().unwrap();
    });
}

/// The shell of the device parses the path of a directory.
#[test]
fn push_directory_refuses_other_paths_and_links_before_it_opens_the_port() {
    let scratch = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let missing = scratch.path().join("missing");
    let source = scratch.path().join("source");
    fs::create_dir(&source).unwrap();
    let push = |destination: &str| {
        let push = ["push-directory", source.to_str().unwrap(), destination];
        device(missing.to_str().unwrap(), &push)
    };
    for destination in [
        "relative",
        "/",
        "/temporary/",
        "/temporary/../system",
        "/temporary/a;reboot",
        "/temporary/a b",
        "/temporary/$HOME",
    ] {
        failed(push(destination), "must be an absolute path");
    }
    fs::create_dir(source.join("a&b")).unwrap();
    failed(push("/temporary/copy"), "must be an absolute path");
    fs::remove_dir(source.join("a&b")).unwrap();
    std::os::unix::fs::symlink("missing", source.join("link")).unwrap();
    failed(push("/temporary/copy"), "not a regular file or a directory");
    fs::remove_file(source.join("link")).unwrap();
    // Other systems refuse to create this name.
    #[cfg(target_os = "linux")]
    {
        let name: &std::ffi::OsStr = std::os::unix::ffi::OsStrExt::from_bytes(b"a\xff");
        fs::write(source.join(name), "").unwrap();
        failed(push("/temporary/copy"), "is not UTF-8");
        fs::remove_file(source.join(name)).unwrap();
    }
    failed(push("/temporary/copy"), "Cannot open");
}

#[test]
fn a_failed_download_leaves_no_local_file() {
    let scratch = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let downloaded = scratch.path().join("download");
    let (mut responder, _terminal, port) = pseudo_terminal();
    thread::scope(|scope| {
        scope.spawn(move || {
            responder.greet();
            responder.expect_read(13);
            for attempt in 0..3 {
                if attempt > 0 {
                    responder.expect(Message::Read { path: REMOTE });
                }
                responder.send(Message::Data {
                    data: b"wrong content",
                });
                responder.send(Message::DataEnd {
                    algorithm: HashAlgorithm::Sha256,
                    digest: [0; 32],
                });
            }
            responder.interrupt();
        });
        failed(
            device(&port, &["pull", REMOTE, downloaded.to_str().unwrap()]),
            "The data arrived with an error each time",
        );
        assert_eq!(fs::read_dir(scratch.path()).unwrap().count(), 0);
    });
}

fn failed(output: Output, diagnostic: &str) {
    assert!(!output.status.success());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains(diagnostic), "{error}");
}

#[test]
fn the_command_line_reports_session_errors() {
    let scratch = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let missing = scratch.path().join("missing");
    failed(
        device(missing.to_str().unwrap(), &["metadata", REMOTE]),
        "Cannot open",
    );
    let (mut responder, terminal, port) = pseudo_terminal();
    let existing = scratch.path().join("existing");
    fs::write(&existing, b"keep").unwrap();
    let pull = ["pull", REMOTE, existing.to_str().unwrap()];
    // The destination check runs before the program opens the port.
    failed(
        device(missing.to_str().unwrap(), &pull),
        "destination already exists",
    );
    assert_eq!(fs::read(&existing).unwrap(), b"keep");
    // A pseudo terminal starts without HUPCL. A serial port has it.
    let mut settings = terminal_settings(&terminal);
    settings.c_cflag |= libc::HUPCL;
    // SAFETY: the structure is valid and the descriptor is open.
    assert_eq!(
        unsafe { libc::tcsetattr(terminal.as_raw_fd(), libc::TCSANOW, &settings) },
        0
    );
    // At the login prompt of a board without a responder, the program sends one
    // frame and nothing else.
    thread::scope(|scope| {
        scope.spawn(|| {
            responder.expect(HELLO);
            responder.text(b"User name: ");
        });
        failed(device(&port, &["metadata", REMOTE]), "No answer on");
    });
    assert!(responder.port.buffer().is_empty());
    assert_eq!(
        responder.port.get_ref().bytes_to_read().unwrap(),
        0,
        "the program sent more than one frame"
    );
    // The port must still release DTR and RTS when it closes.
    assert_ne!(terminal_settings(&terminal).c_cflag & libc::HUPCL, 0);
    thread::scope(|scope| {
        let worker = scope.spawn(move || {
            responder.expect_start();
            // The greeting of version 4 has no number.
            let mut greeting = vec![0x81, 4, 1, 0, 2, 1];
            greeting.extend(console_protocol::crc32(&greeting).to_le_bytes());
            responder.text(format!("~XC{}\n", STANDARD.encode(greeting)).as_bytes());
            responder.interrupt();
            responder.greet();
            responder.expect(Message::Remove { path: REMOTE });
            responder.send(Message::Failure {
                code: FailureCode::PermissionDenied,
                text: "Cannot remove this file.",
            });
            responder.interrupt();
            // `push` stops when the device cannot tell whether the file exists.
            responder.greet();
            responder.expect(Message::Statistics { path: REMOTE });
            responder.send(Message::Failure {
                code: FailureCode::PermissionDenied,
                text: "Cannot read this directory.",
            });
            responder.interrupt();
            responder.greet();
            responder.expect(Message::Statistics { path: REMOTE });
            responder.interrupt();
            responder
        });
        let stat = ["metadata", REMOTE];
        let push = ["push", scratch.path().to_str().unwrap(), REMOTE];
        for mode in ["8", "1000", "rwx", ""] {
            let push = ["push", "--mode", mode, "missing", REMOTE];
            failed(
                device(missing.to_str().unwrap(), &push),
                "octal number from 0 to 777",
            );
        }
        failed(
            device(missing.to_str().unwrap(), &push),
            "must be a regular file",
        );
        let unreachable_destination = missing.join("download");
        let pull = ["pull", REMOTE, unreachable_destination.to_str().unwrap()];
        failed(device(&port, &pull), "No such file or directory");
        failed(
            device(&port, &stat),
            "The device uses an older version of the console protocol. Update its firmware.",
        );
        failed(device(&port, &["remove", REMOTE]), "Permission denied");
        let push = ["push", existing.to_str().unwrap(), REMOTE];
        failed(device(&port, &push), "Permission denied");
        failed(device(&port, &stat), "The device did not send a response");
        worker.join().unwrap();
    });
}

#[test]
fn a_timeout_after_the_shell_prompt_reports_the_missing_greeting() {
    let (mut responder, _terminal, port) = pseudo_terminal();
    thread::scope(|scope| {
        scope.spawn(move || {
            responder.expect_start();
            // The shell prompt was found and the start command was typed.
            // Send no greeting: the command times out waiting for it. It then
            // stops the responder that may run.
            responder.interrupt();
            responder
        });
        let output = device(&port, &["metadata", REMOTE]);
        assert!(!output.status.success());
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(error.contains("No answer on"), "{error}");
    });
}

fn cancel(child: Child, responder: &mut Responder, diagnostic: &str) {
    // SAFETY: the live child belongs to this test.
    assert_eq!(
        unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGINT) },
        0
    );
    responder.interrupt();
    failed(
        child.wait_with_output().unwrap(),
        &format!("Transfer interrupted by Control+C.{diagnostic}"),
    );
}

#[test]
fn control_c_discards_an_incomplete_transfer() {
    let scratch = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let local = scratch.path().join("download");
    let (mut responder, _terminal, port) = pseudo_terminal();
    let child = device_command(&port, &["pull", REMOTE, local.to_str().unwrap()])
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    responder.greet();
    responder.expect_read(100);
    responder.send(Message::Data {
        data: b"partial file",
    });
    assert_eq!(fs::read_dir(scratch.path()).unwrap().count(), 1);
    cancel(child, &mut responder, "");
    assert_eq!(fs::read_dir(scratch.path()).unwrap().count(), 0);

    let data = [42; MAXIMUM_DATA * 2];
    fs::write(&local, data).unwrap();
    fs::set_permissions(&local, fs::Permissions::from_mode(0o640)).unwrap();
    let child = device_command(&port, &["push", local.to_str().unwrap(), REMOTE])
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    responder.greet();
    responder.expect_missing();
    responder.expect(Message::WriteBegin {
        path: REMOTE,
        size: data.len() as u64,
        mode: Some(0o640),
    });
    responder.send(Message::Done);
    responder.expect(Message::WriteData {
        data: &data[..MAXIMUM_DATA],
    });
    cancel(child, &mut responder, "");

    // The acknowledgement of the last chunk and some console text arrive late.
    // They must not disturb the next command.
    responder.send(Message::Done);
    responder.text(b"Late output\n");
    let child = device_command(&port, &["metadata", REMOTE])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    responder.greet();
    responder.expect(Message::Statistics { path: REMOTE });
    responder.send(Message::FileStatistics {
        kind: EntryKind::File,
        size: 3,
    });
    responder.end();
    successful(child.wait_with_output().unwrap());
}

/// Write a password that exists only for the time of the test.
fn password_file(directory: &std::path::Path) -> (String, String) {
    let password = format!("test-{:?}", std::time::Instant::now());
    let path = directory.join("password");
    // A person writes this file with a text editor.
    fs::write(&path, format!("{password}\r\nOther text\n")).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    (password, path.to_str().unwrap().into())
}

#[test]
fn identify_shows_the_device_and_the_state_of_the_session() {
    let (mut responder, _terminal, port) = pseudo_terminal();
    for (state, text) in [
        (SessionState::AccountRequired, "no account exists"),
        (SessionState::SignInRequired, "nobody is logged in"),
        (
            SessionState::Disabled,
            "management sessions are not allowed",
        ),
        (SessionState::Unprivileged, "read only"),
        (SessionState::Privileged, "all rights"),
    ] {
        responder = thread::scope(|scope| {
            let worker = scope.spawn(move || {
                responder.greet_at_login(state);
                responder.expect(Message::Describe);
                for (identifier, value) in [
                    (property::BOARD, "test-board"),
                    (property::FLASH_LAYOUT, "sha256:00"),
                    (property::STORAGE_FORMAT, "1"),
                    (property::USER_NAME, "guest"),
                ] {
                    responder.send(Message::Property { identifier, value });
                }
                responder.send(Message::Done);
                responder.end();
                responder
            });
            let output = successful(device(&port, &["identify"]));
            assert_eq!(
                String::from_utf8(output.stdout).unwrap(),
                format!(
                    "board\ttest-board\nflash layout\tsha256:00\nstorage format\t1\nuser\tguest\nsession\t{text}\n"
                )
            );
            worker.join().unwrap()
        });
    }
}

#[test]
fn a_host_signs_in_and_allows_management_sessions() {
    let scratch = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let (password, file) = password_file(scratch.path());
    let (mut responder, _terminal, port) = pseudo_terminal();
    let command = |arguments: &[&str]| {
        let mut command = device_command(&port, &["--password-file", &file]);
        command.args(arguments).output().unwrap()
    };
    thread::scope(|scope| {
        let password = &password;
        let worker = scope.spawn(move || {
            let credentials = |creates_account| {
                let (user_name, password) = ("alice", Password(password));
                if creates_account {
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
            };
            for (locked, creates_account) in [
                (SessionState::AccountRequired, true),
                (SessionState::SignInRequired, false),
            ] {
                // The password follows a second `Hello`.
                responder.greet_at_login(locked);
                responder.greet_at_login(locked);
                responder.expect(credentials(creates_account));
                responder.send(welcome(SessionState::Disabled));
                if !creates_account {
                    responder.expect(Message::Enable);
                    responder.send(welcome(SessionState::Privileged));
                }
                responder.end();
            }
            for _ in 0..2 {
                responder.greet_at_login(SessionState::SignInRequired);
            }
            responder.expect(credentials(false));
            responder.send(Message::Failure {
                code: FailureCode::AuthenticationFailed,
                text: "Sign-in failed.",
            });
            responder.interrupt();
            responder
        });
        successful(command(&["create-first-account", "alice"]));
        successful(command(&["--user", "alice", "enable"]));
        fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).unwrap();
        let output = command(&["--user", "alice", "list", "/"]);
        assert!(String::from_utf8_lossy(&output.stderr).contains("can read the password file"));
        assert!(!String::from_utf8_lossy(&output.stderr).contains(password.as_str()));
        failed(output, "Sign-in failed.");
        worker.join().unwrap();
    });
}

/// `xila device` with `terminal` as its controlling terminal, or without one.
fn device_with_terminal(terminal: Option<&TTYPort>, port: &str, arguments: &[&str]) -> Child {
    let device = device_command(port, arguments);
    let mut command = Command::new("setsid");
    command.arg("--wait").stdin(Stdio::null());
    if let Some(terminal) = terminal {
        let terminal = fs::File::options()
            .read(true)
            .write(true)
            .open(terminal.name().unwrap());
        command.arg("--ctty").stdin(terminal.unwrap());
    }
    command.arg(device.get_program()).args(device.get_args());
    command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}

/// Type `password` after `prompt`, when the terminal does not show it. Return
/// the text of the terminal.
fn type_password(person: &mut TTYPort, terminal: &TTYPort, prompt: &str, password: &str) -> String {
    let mut text = Vec::new();
    while !text.ends_with(prompt.as_bytes()) {
        let mut byte = [0];
        person.read_exact(&mut byte).unwrap();
        text.extend(byte);
    }
    while terminal_settings(terminal).c_lflag & libc::ECHO != 0 {
        thread::sleep(Duration::from_millis(1));
    }
    person
        .write_all(format!("{password}\n").as_bytes())
        .unwrap();
    String::from_utf8(text).unwrap()
}

#[test]
fn a_person_types_a_new_password_two_times() {
    let scratch = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let (password, _) = password_file(scratch.path());
    let (mut person, terminal) = TTYPort::pair().unwrap();
    person.set_timeout(Duration::from_secs(10)).unwrap();
    let (mut responder, _terminal, port) = pseudo_terminal();
    let create = ["create-first-account", "alice"];
    let mut enter = |second: &str| {
        let child = device_with_terminal(Some(&terminal), &port, &create);
        let prompt = "Password of alice on the device: ";
        let mut text = type_password(&mut person, &terminal, prompt, &password);
        text += &type_password(
            &mut person,
            &terminal,
            "Password of alice on the device again: ",
            second,
        );
        assert!(!text.contains(&password));
        child
    };
    let child = enter(&password[1..]);
    failed(
        child.wait_with_output().unwrap(),
        "The two passwords are different.",
    );
    let child = enter(&password);
    for _ in 0..2 {
        responder.greet_at_login(SessionState::AccountRequired);
    }
    responder.expect(Message::CreateFirstAccount {
        user_name: "alice",
        password: Password(&password),
    });
    responder.send(welcome(SessionState::Disabled));
    responder.end();
    successful(child.wait_with_output().unwrap());
}

/// For example in a scheduled task.
#[test]
fn a_password_needs_a_terminal_or_a_file() {
    let child = device_with_terminal(None, "missing", &["--user", "alice", "enable"]);
    failed(
        child.wait_with_output().unwrap(),
        "Without a terminal, use `--password-file`.",
    );
}

/// Another person creates the account between the two answers of the device.
#[test]
fn a_first_account_that_exists_now_stops_the_command() {
    let scratch = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let (_, file) = password_file(scratch.path());
    let (mut responder, _terminal, port) = pseudo_terminal();
    thread::scope(|scope| {
        scope.spawn(move || {
            responder.greet_at_login(SessionState::AccountRequired);
            responder.greet_at_login(SessionState::SignInRequired);
            responder.interrupt();
        });
        let create = ["--password-file", &file, "create-first-account", "alice"];
        failed(
            device(&port, &create),
            "The session does not permit this request.",
        );
    });
}

/// A serial bridge loses characters of a longer line.
#[test]
fn a_serial_line_refuses_credentials_that_need_a_long_frame() {
    let scratch = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let (password, file) = password_file(scratch.path());
    fs::write(&file, password.repeat(200 / password.len() + 1)).unwrap();
    let (mut responder, _terminal, port) = pseudo_terminal();
    thread::scope(|scope| {
        scope.spawn(move || {
            responder.greet_at_login(SessionState::SignInRequired);
            responder.interrupt();
        });
        let output = Command::new(env!("CARGO_BIN_EXE_xila"))
            .args(["device", "--port", &port, "--timeout", "2"])
            .args(["--user", "alice", "--password-file", &file, "enable"])
            .output();
        failed(output.unwrap(), "are too long for this connection");
    });
}

#[test]
fn a_program_that_does_not_exist_stops_the_command() {
    let (mut responder, _terminal, port) = pseudo_terminal();
    thread::scope(|scope| {
        scope.spawn(move || {
            responder.greet();
            responder.expect(Message::Run {
                path: "missing",
                arguments: "",
            });
            responder.send(Message::Failure {
                code: FailureCode::NotFound,
                text: "The program does not exist.",
            });
            responder.interrupt();
        });
        let output = device(&port, &["run", "missing"]);
        failed(output, "The program does not exist.");
    });
}

#[test]
fn the_applications_are_listed_and_removed() {
    const RECORDS: &str = "/configuration/system/packages/installed";
    let digest = "a".repeat(64);
    let record = format!(
        r#"{{"format_version":3,"name":"org.example.clock","version":"1.2.0","archive_sha256":"{digest}"}}"#
    );
    let (mut responder, _terminal, port) = pseudo_terminal();
    thread::scope(|scope| {
        let record = &record;
        scope.spawn(move || {
            responder.greet();
            responder.expect(Message::List { path: RECORDS });
            for name in ["org.example.clock.json", "org.example.damaged.json"] {
                responder.send(Message::Entry {
                    kind: EntryKind::File,
                    size: 1,
                    name,
                });
            }
            responder.send(Message::Done);
            for (name, content) in [("clock", record.as_bytes()), ("damaged", b"{")] {
                let path = &format!("{RECORDS}/org.example.{name}.json");
                responder.expect(Message::Statistics { path });
                responder.send(Message::FileStatistics {
                    kind: EntryKind::File,
                    size: content.len() as u64,
                });
                responder.expect(Message::Read { path });
                responder.send(Message::Data { data: content });
                responder.send(Message::DataEnd {
                    algorithm: HashAlgorithm::Sha256,
                    digest: Sha256::digest(content).into(),
                });
            }
            responder.end();

            for (arguments, status) in [
                ("remove\0org.example.clock", 0),
                ("remove\0org.example.clock", 3),
                ("recover", 0),
            ] {
                responder.greet();
                responder.expect(Message::Run {
                    path: "package",
                    arguments,
                });
                responder.send(Message::Done);
                responder.send(Message::Data {
                    data: b"First\n\x1b[2JLast\x07\n",
                });
                responder.send(Message::Exited {
                    status,
                    output_size: 16,
                });
                if arguments == "recover" {
                    responder.expect(Message::List {
                        path: "/data/system/installation",
                    });
                    responder.send(Message::Failure {
                        code: FailureCode::NotFound,
                        text: "Text",
                    });
                }
                if status == 0 {
                    responder.end();
                } else {
                    responder.interrupt();
                }
            }
            responder.greet();
            responder.interrupt();

            responder.greet();
            responder.expect(Message::List { path: RECORDS });
            responder.send(Message::Done);
            responder.end();

            responder.greet();
            responder.expect(Message::Run {
                path: "package",
                arguments: "recover",
            });
            responder.send(Message::Done);
            // The device restarts, and another person starts a session.
            responder.send_numbered(NO_REQUEST, welcome(SessionState::Privileged));
        });
        let output = successful(device(&port, &["applications"]));
        assert_eq!(
            String::from_utf8(output.stdout).unwrap(),
            format!(
                "org.example.clock\t1.2.0\t-\t{digest}\norg.example.damaged\tunknown\tunknown\tunknown\n"
            )
        );
        let remove = ["remove-application", "org.example.clock"];
        let shown = |output: Output| String::from_utf8(output.stderr).unwrap();
        // The other control characters could change what the terminal shows.
        let text = "First\n\\u{1b}[2JLast\\u{7}";
        assert!(shown(successful(device(&port, &remove))).contains(text));
        failed(
            device(&port, &remove),
            &format!(
                "Another package operation did not end. Try again. The device says: {text}\nIf this occurs again, use `recover-applications`."
            ),
        );
        assert!(shown(successful(device(&port, &["recover-applications"]))).contains(text));
        failed(
            device(&port, &["remove-application", "--", "--all"]),
            "The name of a package",
        );
        assert!(
            shown(successful(device(&port, &["applications"])))
                .contains("No application is installed.")
        );
        failed(
            device(&port, &["recover-applications"]),
            "The operation can be complete, partial or not started. Use `applications` to see the result",
        );
    });
}

#[test]
fn a_change_can_end_without_a_text_and_without_a_result() {
    let (mut responder, terminal, port) = pseudo_terminal();
    // The command must not keep this end of the terminal open.
    // SAFETY: the descriptor is open.
    let result = unsafe {
        libc::fcntl(
            responder.port.get_ref().as_raw_fd(),
            libc::F_SETFD,
            libc::FD_CLOEXEC,
        )
    };
    assert_eq!(result, 0);
    let recover = Message::Run {
        path: "package",
        arguments: "recover",
    };
    thread::scope(|scope| {
        scope.spawn(move || {
            responder.greet();
            responder.expect(recover);
            responder.send(Message::Done);
            responder.text(b"A line of the log\r\n");
            responder.send(Message::Exited {
                status: 0,
                output_size: 0,
            });
            responder.expect(Message::List {
                path: "/data/system/installation",
            });
            responder.send(Message::Failure {
                code: FailureCode::NotFound,
                text: "Text",
            });
            responder.end();

            responder.greet();
            responder.expect(recover);
            responder.send(Message::Done);
            // The person removes the cable.
            drop((responder, terminal));
        });
        let output = successful(device(&port, &["recover-applications"]));
        let shown = String::from_utf8(output.stderr).unwrap();
        assert!(shown.contains("A line of the log"), "{shown}");
        assert!(
            shown.contains("No operation on the applications is interrupted now."),
            "{shown}"
        );
        failed(
            device(&port, &["recover-applications"]),
            " The operation can be complete, partial or not started. Use `applications`",
        );
    });
}

#[test]
fn control_c_during_a_change_tells_that_the_result_is_unknown() {
    let (mut responder, _terminal, port) = pseudo_terminal();
    let child = device_command(&port, &["remove-application", "org.example.clock"])
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    responder.greet();
    assert_eq!(responder.receive_run(), "package remove org.example.clock");
    responder.send(Message::Done);
    let text = " The operation can be complete, partial or not started. Use `applications`";
    cancel(child, &mut responder, text);
}

#[test]
fn an_application_is_installed_from_local_files() {
    const DIRECTORY: &str = "/data/system/installation";
    const RECORD: &str = "/configuration/system/packages/installed/org.example.clock.json";
    let archive = b"Archive";
    let digest: String = Sha256::digest(archive)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let entry = format!(
        r#"{{"format_version":5,"name":"org.example.clock","version":"1.2.0","target":"wasm32-wasip1","xila_version":"0.1","capabilities":[],"package_key":{{"generation":1,"public_key":"ed25519:WGZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmY="}},"archive":{{"url":"https://xila.example/clock.xpk","sha256":"{digest}","size":7}}}}"#
    );
    let record = format!(
        r#"{{"format_version":3,"name":"org.example.clock","version":"1.2.0","archive_sha256":"{digest}"}}"#
    );
    let scratch = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let local = |path: &str| scratch.path().join(path).to_str().unwrap().to_owned();
    fs::create_dir_all(local("registry/packages/org/example/clock")).unwrap();
    fs::write(local("clock.xpk"), archive).unwrap();
    fs::write(local("other.xpk"), b"Other").unwrap();
    fs::write(local("registry/root.json"), b"Root").unwrap();
    fs::write(local("registry/README.md"), b"Not sent").unwrap();
    let path = "registry/packages/org/example/clock/1.2.0.json";
    fs::write(local(path), &entry).unwrap();

    let (mut responder, _terminal, port) = pseudo_terminal();
    thread::scope(|scope| {
        let (entry, record) = (&entry, &record);
        scope.spawn(move || {
            let succeed = |responder: &mut Responder| {
                responder.send(Message::Done);
                responder.send(Message::Exited {
                    status: 0,
                    output_size: 0,
                });
            };
            let remove = |responder: &mut Responder, path: &str| {
                responder.expect(Message::Remove { path });
                responder.send(Message::Done);
            };
            responder.greet();
            responder.expect_missing_path(RECORD);
            // The time comes from the clock of this computer.
            let request = responder.receive_run();
            let time = request
                .strip_prefix("command_line_shell -c date --set ")
                .unwrap();
            assert_eq!((time.len(), &time[..2], &time[19..]), (20, "20", "Z"));
            succeed(&mut responder);
            responder.expect(Message::List { path: DIRECTORY });
            responder.send(Message::Failure {
                code: FailureCode::NotFound,
                text: "Text",
            });
            let packages = format!("{DIRECTORY}/packages");
            let organization = format!("{packages}/org");
            let example = format!("{organization}/example");
            let clock = format!("{example}/clock");
            for directory in [DIRECTORY, &packages, &organization, &example, &clock] {
                let request = responder.receive_run();
                assert_eq!(
                    request,
                    format!("command_line_shell -c mkdir {directory}")
                );
                succeed(&mut responder);
            }
            for (path, content) in [
                ("packages/org/example/clock/1.2.0.json", entry.as_bytes()),
                ("root.json", b"Root"),
                ("archive.xpk", archive),
            ] {
                responder.expect(Message::WriteBegin {
                    path: &format!("{DIRECTORY}/{path}"),
                    size: content.len() as u64,
                    mode: None,
                });
                responder.send(Message::Done);
                for data in content.chunks(MAXIMUM_DATA) {
                    responder.expect(Message::WriteData { data });
                    responder.send(Message::Done);
                }
                responder.expect(Message::WriteEnd {
                    algorithm: HashAlgorithm::Sha256,
                    digest: Sha256::digest(content).into(),
                });
                responder.send(Message::Done);
            }
            assert_eq!(
                responder.receive_run(),
                "package install /data/system/installation/archive.xpk --registry-files /data/system/installation --repository xila --allow-services"
            );
            succeed(&mut responder);
            responder.expect(Message::Statistics { path: RECORD });
            responder.send(Message::FileStatistics {
                kind: EntryKind::File,
                size: record.len() as u64,
            });
            responder.expect(Message::Read { path: RECORD });
            responder.send(Message::Data {
                data: record.as_bytes(),
            });
            responder.send(Message::DataEnd {
                algorithm: HashAlgorithm::Sha256,
                digest: Sha256::digest(record.as_bytes()).into(),
            });
            responder.expect(Message::List { path: DIRECTORY });
            responder.send(Message::Entry {
                kind: EntryKind::File,
                size: 7,
                name: "archive.xpk",
            });
            responder.send(Message::Done);
            remove(&mut responder, &format!("{DIRECTORY}/archive.xpk"));
            remove(&mut responder, DIRECTORY);
            responder.end();

            responder.greet();
            responder.interrupt();
        });
        let (registry, archive) = (local("registry"), local("clock.xpk"));
        let install = ["install-application", "--registry-files", &registry];
        let options = ["--repository", "xila", "--allow-services", &archive];
        let output = successful(device(&port, &[&install[..], &options].concat()));
        let shown = String::from_utf8(output.stderr).unwrap();
        let total = entry.len() + 4 + 7;
        let sent = format!("Sent {} of {total} bytes.", entry.len());
        for text in [
            "Preparing the device.",
            &sent,
            "The device checks and installs the archive.",
            "Installed org.example.clock 1.2.0.",
        ] {
            assert!(shown.contains(text), "{shown}");
        }
        failed(
            device(&port, &[&install[..], &[&local("other.xpk")]].concat()),
            "The registry files have no entry for this archive.",
        );
    });
}

#[test]
fn the_settings_are_shown_and_changed() {
    const TIME_ZONE: &str = "/configuration/system/time_zone.json";
    const TIME_SERVERS: &str = "/configuration/system/sntp.json";
    const HOST_NAME: &str = "/configuration/system/multicast_dns.json";
    const WIFI: &str = "/configuration/system/wifi.json";
    let scratch = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let phrase = format!("test-{:?}", std::time::Instant::now());
    let file = scratch.path().join("network");
    fs::write(&file, format!("{phrase}\n")).unwrap();
    let file = file.to_str().unwrap();
    let network = format!(
        r#"{{"version":1,"ssid":"Home","authentication":"wpa2_personal","credential":"{phrase}"}}"#
    );
    let (mut responder, _terminal, port) = pseudo_terminal();
    thread::scope(|scope| {
        scope.spawn(move || {
            let write = |responder: &mut Responder, path: &str, mode, content: &str| {
                responder.expect_missing_path(&format!("{path}.transfer"));
                responder.expect(Message::WriteBegin {
                    path,
                    size: content.len() as u64,
                    mode: Some(mode),
                });
                responder.send(Message::Done);
                responder.expect(Message::WriteData {
                    data: content.as_bytes(),
                });
                responder.send(Message::Done);
                responder.expect(Message::WriteEnd {
                    algorithm: HashAlgorithm::Sha256,
                    digest: Sha256::digest(content).into(),
                });
                responder.send(Message::Done);
            };
            let read = |responder: &mut Responder, path: &str, content: &str| {
                responder.expect(Message::Statistics { path });
                responder.send(Message::FileStatistics {
                    kind: EntryKind::File,
                    size: content.len() as u64,
                });
                responder.expect(Message::Read { path });
                responder.send(Message::Data {
                    data: content.as_bytes(),
                });
                responder.send(Message::DataEnd {
                    algorithm: HashAlgorithm::Sha256,
                    digest: Sha256::digest(content).into(),
                });
            };
            let kitchen = r#"{"host_name":"kitchen"}"#;
            responder.greet();
            read(&mut responder, TIME_ZONE, r#"{"time_zone":"UTC0"}"#);
            responder.expect_missing_path(TIME_SERVERS);
            read(&mut responder, HOST_NAME, kitchen);
            responder.end();

            // This command has the name of the device.
            responder.greet();
            read(&mut responder, HOST_NAME, kitchen);
            responder.end();

            responder.greet();
            responder.expect_missing_path(TIME_ZONE);
            let content = r#"{"name":"Etc/UTC","time_zone":"UTC0"}"#;
            write(&mut responder, TIME_ZONE, 0o644, content);
            responder.expect_missing_path(TIME_SERVERS);
            let content = r#"{"servers":["a.example","b.example"]}"#;
            write(&mut responder, TIME_SERVERS, 0o644, content);
            responder.end();

            responder.greet();
            write(&mut responder, WIFI, 0o600, &network);
            responder.end();

            responder.greet();
            let content = r#"{"version":1,"ssid":"Cafe","authentication":"open","credential":""}"#;
            write(&mut responder, WIFI, 0o600, content);
            responder.end();

            responder.greet();
            assert_eq!(responder.receive_run(), "command_line_shell -c reboot");
            responder.send(Message::Done);
            // The device starts again, and another person opens a session.
            responder.send_numbered(NO_REQUEST, welcome(SessionState::Privileged));
        });
        let output = successful(device(&port, &["settings"]));
        assert_eq!(
            String::from_utf8(output.stdout).unwrap(),
            "time zone\t-\tUTC0\ntime servers\t-\nhost name\tkitchen\n"
        );
        let change = |arguments: &[&str], text: &str| {
            let output = successful(device(&port, &[&["settings"], arguments].concat()));
            let shown = String::from_utf8(output.stderr).unwrap();
            assert!(shown.contains(text), "{shown}");
        };
        change(
            &["--host-name", "kitchen"],
            "The device already has these settings. It uses them after `restart`.",
        );
        let servers = ["--time-servers", "a.example,b.example"];
        change(
            &[&["--time-zone", "Etc/UTC"], &servers[..]].concat(),
            "The device uses the new settings after `restart`.",
        );
        let wifi = ["wifi", "Home", "--network-password-file", file];
        successful(device(&port, &wifi));
        successful(device(&port, &["wifi", "Cafe", "--open"]));
        successful(device(&port, &["restart"]));

        // These commands do not open the port.
        failed(
            device(&port, &["settings", "--time-zone", "Europe/Nowhere"]),
            "is not a name of the IANA database",
        );
        failed(
            device(&port, &[&wifi[..], &["--open"]].concat()),
            "exclude each other",
        );
        failed(
            device_with_terminal(None, &port, &["wifi", "Home"])
                .wait_with_output()
                .unwrap(),
            "Without a terminal, use `--network-password-file`.",
        );
    });
}

/// The firmware makes the USB port of some boards. A board can confirm the restart first.
#[cfg(target_os = "linux")]
#[test]
fn a_restart_can_remove_the_port() {
    for delay in [None, Some(0), Some(30)] {
        let (mut responder, _terminal, port) = pseudo_terminal();
        let controller = responder.port.get_ref().as_raw_fd();
        // SAFETY: the descriptor is open. The command must not keep it open.
        let result = unsafe { libc::fcntl(controller, libc::F_SETFD, libc::FD_CLOEXEC) };
        assert_eq!(result, 0);
        thread::scope(|scope| {
            scope.spawn(move || {
                responder.greet();
                assert_eq!(responder.receive_run(), "command_line_shell -c reboot");
                responder.send(Message::Done);
                if let Some(delay) = delay {
                    responder.send(Message::Exited {
                        status: 0,
                        output_size: 0,
                    });
                    thread::sleep(Duration::from_millis(delay));
                }
            });
            let output = successful(device(&port, &["restart"]));
            let shown = String::from_utf8(output.stderr).unwrap();
            assert!(shown.contains("did not refuse the restart"), "{shown}");
        });
    }
}

/// The program ended well, and a file with its output has a gap.
#[test]
fn an_output_with_a_gap_is_an_error() {
    let (mut responder, _terminal, port) = pseudo_terminal();
    thread::scope(|scope| {
        scope.spawn(move || {
            responder.greet();
            responder.expect(Message::Run {
                path: "package",
                arguments: "",
            });
            responder.send(Message::Done);
            responder.send(Message::Data { data: b"Last\n" });
            responder.send(Message::Exited {
                status: 0,
                output_size: 11,
            });
            responder.interrupt();
        });
        let output = device(&port, &["run", "package"]);
        assert_eq!(output.stdout, b"Last\n");
        failed(output, "The output is not complete");
    });
}

#[test]
fn a_new_session_state_during_a_program_is_an_error() {
    let (mut responder, _terminal, port) = pseudo_terminal();
    thread::scope(|scope| {
        scope.spawn(move || {
            responder.greet();
            responder.expect(Message::Run {
                path: "package",
                arguments: "",
            });
            responder.send(Message::Done);
            responder.send(welcome(SessionState::SignInRequired));
            responder.interrupt();
        });
        let output = device(&port, &["run", "package"]);
        assert_eq!(output.stdout, b"");
        failed(output, "does not belong to the request");
    });
}

/// The setting is a file on the device, and a second `enable` changes nothing.
#[test]
fn a_device_that_allows_sessions_needs_no_request_to_enable_them() {
    let (mut responder, _terminal, port) = pseudo_terminal();
    thread::scope(|scope| {
        scope.spawn(move || {
            responder.greet();
            responder.end();
        });
        let output = successful(device(&port, &["enable"]));
        assert!(String::from_utf8_lossy(&output.stderr).contains("allows management sessions"));
    });
}

#[test]
fn each_state_of_the_device_has_its_advice() {
    let scratch = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let (_, file) = password_file(scratch.path());
    let sign_in = ["--user", "alice", "--password-file", &file, "list", "/"];
    let create = ["--password-file", &file, "create-first-account", "alice"];
    let list = ["list", "/"];
    let cases: [(SessionState, &[&str], &str); 7] = [
        (
            SessionState::AccountRequired,
            &list,
            "create-first-account NAME",
        ),
        (
            SessionState::AccountRequired,
            &sign_in,
            "create-first-account NAME",
        ),
        (
            SessionState::SignInRequired,
            &list,
            "Sign in with `--user NAME`",
        ),
        (
            SessionState::SignInRequired,
            &create,
            "already has an account",
        ),
        (SessionState::Disabled, &list, "Allow them with `enable`"),
        (SessionState::Privileged, &create, "already has an account"),
        (SessionState::Privileged, &sign_in, "Log out there"),
    ];
    let (mut responder, _terminal, port) = pseudo_terminal();
    for (state, arguments, advice) in cases {
        responder = thread::scope(|scope| {
            let worker = scope.spawn(move || {
                responder.greet_at_login(state);
                responder.interrupt();
                responder
            });
            failed(device(&port, arguments), advice);
            worker.join().unwrap()
        });
    }
    // These need no device.
    let missing = scratch.path().join("missing");
    let missing = missing.to_str().unwrap();
    let empty = scratch.path().join("empty");
    fs::write(&empty, "\nOther text").unwrap();
    let empty = empty.to_str().unwrap();
    for (arguments, diagnostic) in [
        (
            &["--password-file", &file, "list", "/"][..],
            "needs `--user`",
        ),
        (
            &["--user", "a", "create-first-account", "b"],
            "Omit `--user`",
        ),
        (
            &["--user", "a", "--password-file", missing, "enable"],
            "Cannot read the password file",
        ),
        (
            &["--user", "a", "--password-file", empty, "enable"],
            "The password is empty",
        ),
        (
            &["--password-file", empty, "create-first-account", "a"],
            "The password is empty",
        ),
    ] {
        failed(device(missing, arguments), diagnostic);
    }
}
