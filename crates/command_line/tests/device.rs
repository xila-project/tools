#![cfg(all(target_os = "linux", feature = "device_transfer"))]

use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    process::{Child, Command, Output, Stdio},
    thread,
    time::Duration,
};

use console_protocol::{
    EntryKind, Event, FailureCode, LineDecoder, MAXIMUM_DATA, MAXIMUM_LINE, Message, Services,
    VERSION, encode_frame,
};
use serialport::{SerialPort, TTYPort};
use sha2::{Digest, Sha256};

const REMOTE: &str = "/temporary/test.bin";

struct Responder {
    port: BufReader<TTYPort>,
    decoder: LineDecoder,
}

impl Responder {
    fn send(&mut self, message: Message<'_>) {
        let mut line = [0; MAXIMUM_LINE];
        let length = encode_frame(&message, &mut line).unwrap();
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
                assert_eq!(frame.unwrap(), message);
                return;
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

    fn expect_start(&mut self) {
        let mut line = String::new();
        self.port.read_line(&mut line).unwrap();
        assert_eq!(line, "transfer serve\n");
    }

    fn greet(&mut self) {
        self.expect_start();
        self.text(b"tester@xila:/$ transfer serve\r\nConsole log ");
        self.send(Message::Welcome {
            version: VERSION,
            privileged: true,
            maximum_data: MAXIMUM_DATA as u16,
            services: Services {
                file_transfer: true,
                debugging: false,
            },
        });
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
    };
    (responder, terminal, name)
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

    let (mut responder, _terminal, port) = pseudo_terminal();
    thread::scope(|scope| {
        let content = &contents;
        let worker = scope.spawn(move || {
            responder.greet();
            responder.expect(Message::WriteBegin {
                path: REMOTE,
                size: content.len() as u64,
            });
            responder.send(Message::Done);
            for chunk in content.chunks(MAXIMUM_DATA) {
                responder.expect(Message::WriteData { data: chunk });
                responder.send(Message::Done);
            }
            let digest = Sha256::digest(content).into();
            responder.expect(Message::WriteEnd { digest });
            responder.send(Message::Done);
            responder.end();

            responder.greet();
            responder.expect(Message::Read { path: REMOTE });
            for chunk in content.chunks(MAXIMUM_DATA) {
                responder.send(Message::Data { data: chunk });
            }
            responder.send(Message::DataEnd { digest });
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
            responder.text(b"First line\r\n");
            responder.send(Message::Done);
            for _ in 0..3 {
                thread::sleep(Duration::from_millis(800));
                responder.text(b"Working\n");
            }
            responder.text(b"Last line");
            responder.send(Message::Exited { status: 7 });
            responder.end();

            responder.greet();
            responder.expect(Message::Remove { path: REMOTE });
            responder.send(Message::Done);
            responder.end();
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
        assert_eq!(
            output.stdout,
            b"First line\nWorking\nWorking\nWorking\nLast line"
        );
        assert!(String::from_utf8_lossy(&output.stderr).contains("exited with status 7"));
        successful(device(&port, &["remove", REMOTE]));
        worker.join().unwrap();
    });
}

#[test]
fn a_failed_download_leaves_no_local_file() {
    let scratch = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let downloaded = scratch.path().join("download");
    let (mut responder, _terminal, port) = pseudo_terminal();
    thread::scope(|scope| {
        scope.spawn(move || {
            responder.greet();
            responder.expect(Message::Read { path: REMOTE });
            responder.send(Message::Data {
                data: b"wrong content",
            });
            responder.send(Message::DataEnd { digest: [0; 32] });
            responder.interrupt();
        });
        failed(
            device(&port, &["pull", REMOTE, downloaded.to_str().unwrap()]),
            "SHA-256 digest does not match",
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
    let (mut responder, _terminal, port) = pseudo_terminal();
    let modem_error = Command::new(env!("CARGO_BIN_EXE_xila"))
        .args(["device", "--port", &port, "metadata", REMOTE])
        .output()
        .unwrap();
    failed(modem_error, "Cannot open");
    failed(
        device(&port, &["metadata", REMOTE]),
        "leave the device at its shell prompt",
    );
    responder.expect_start();
    thread::scope(|scope| {
        let worker = scope.spawn(move || {
            responder.expect_start();
            responder.send(Message::Welcome {
                version: VERSION - 1,
                privileged: false,
                maximum_data: MAXIMUM_DATA as u16,
                services: Services::default(),
            });
            responder.expect_start();
            responder.text(b"User name: ");
            responder.greet();
            responder.expect(Message::Remove { path: REMOTE });
            responder.send(Message::Failure {
                code: FailureCode::PermissionDenied,
                text: "Cannot remove this file.",
            });
            responder.interrupt();
            responder.greet();
            responder.expect(Message::Statistics { path: REMOTE });
            responder.interrupt();
            responder
        });
        let stat = ["metadata", REMOTE];
        let push = ["push", scratch.path().to_str().unwrap(), REMOTE];
        failed(
            device(missing.to_str().unwrap(), &push),
            "must be a regular file",
        );
        let unreachable_destination = missing.join("download");
        let pull = ["pull", REMOTE, unreachable_destination.to_str().unwrap()];
        failed(device(&port, &pull), "No such file or directory");
        failed(device(&port, &stat), "Cannot start the transfer session");
        failed(device(&port, &stat), "Log in on the device console");
        failed(device(&port, &["remove", REMOTE]), "Permission denied");
        failed(device(&port, &stat), "The device transfer timed out");
        worker.join().unwrap();
    });
}

fn cancel(child: Child, responder: &mut Responder) {
    // SAFETY: the live child belongs to this test.
    assert_eq!(
        unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGINT) },
        0
    );
    responder.interrupt();
    failed(
        child.wait_with_output().unwrap(),
        "Transfer interrupted by Control+C",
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
    responder.expect(Message::Read { path: REMOTE });
    responder.send(Message::Data {
        data: b"partial file",
    });
    assert_eq!(fs::read_dir(scratch.path()).unwrap().count(), 1);
    cancel(child, &mut responder);
    assert_eq!(fs::read_dir(scratch.path()).unwrap().count(), 0);

    let data = [42; MAXIMUM_DATA * 2];
    fs::write(&local, data).unwrap();
    let child = device_command(&port, &["push", local.to_str().unwrap(), REMOTE])
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    responder.greet();
    responder.expect(Message::WriteBegin {
        path: REMOTE,
        size: data.len() as u64,
    });
    responder.send(Message::Done);
    responder.expect(Message::WriteData {
        data: &data[..MAXIMUM_DATA],
    });
    cancel(child, &mut responder);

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
