#![cfg(all(target_os = "linux", feature = "device_transfer"))]

use std::{
    fs,
    io::{BufReader, Read, Write},
    process::{Command, Output},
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
    fn new(port: TTYPort) -> Self {
        Self {
            port: BufReader::new(port),
            decoder: LineDecoder::new(),
        }
    }

    fn send(&mut self, message: Message<'_>) {
        let mut line = [0; MAXIMUM_LINE];
        let length = encode_frame(&message, &mut line).unwrap();
        self.port.get_mut().write_all(&line[..length]).unwrap();
    }

    fn receive<Value>(&mut self, accept: impl FnOnce(Message<'_>) -> Value) -> Value {
        let mut byte = [0];
        loop {
            self.port.read_exact(&mut byte).unwrap();
            if let Some(Event::Line {
                frame: Some(frame), ..
            }) = self.decoder.push(byte[0])
            {
                return accept(frame.unwrap());
            }
        }
    }

    fn expect(&mut self, message: Message<'_>) {
        self.receive(|received| assert_eq!(received, message));
    }

    fn greet(&mut self) {
        self.expect(Message::Hello { version: VERSION });
        self.port.get_mut().write_all(b"Console log ").unwrap();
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
    (Responder::new(controller), terminal, name)
}

fn device(port: &str, arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_xila"))
        .args(["device", "--port", port, "--timeout", "2"])
        .args(arguments)
        .output()
        .unwrap()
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
            for chunk in content.chunks(176) {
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
            responder
                .port
                .get_mut()
                .write_all(b"First line\r\n")
                .unwrap();
            responder.send(Message::Done);
            responder.port.get_mut().write_all(b"Last line").unwrap();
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
        successful(device(
            &port,
            &[
                "--pseudo-terminal",
                "pull",
                REMOTE,
                downloaded.to_str().unwrap(),
            ],
        ));
        assert_eq!(fs::read(&downloaded).unwrap(), contents);
        let output = successful(device(&port, &["ls", "/temporary"]));
        assert_eq!(output.stdout, b"File\t1190\t\"test.bin\"\n");
        let output = successful(device(&port, &["stat", REMOTE]));
        assert_eq!(output.stdout, b"File\t1190\n");
        let output = device(
            &port,
            &["run", "package", "--", "list", "--example", "two words"],
        );
        assert!(!output.status.success());
        assert_eq!(output.stdout, b"First line\nLast line");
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
            let mut byte = [0];
            responder.port.read_exact(&mut byte).unwrap();
            assert_eq!(byte, [console_protocol::INTERRUPT]);
        });
        let output = device(&port, &["pull", REMOTE, downloaded.to_str().unwrap()]);
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("SHA-256 digest does not match"));
        assert_eq!(fs::read_dir(scratch.path()).unwrap().count(), 0);
    });
}

#[test]
fn the_command_line_explains_a_missing_responder_and_permission_denied() {
    let (mut responder, _terminal, port) = pseudo_terminal();
    let output = device(&port, &["stat", REMOTE]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("start 'transfer serve'"));

    // Consume the Hello request that timed out on the host.
    responder.expect(Message::Hello { version: VERSION });
    thread::scope(|scope| {
        scope.spawn(move || {
            responder.greet();
            responder.expect(Message::Remove { path: REMOTE });
            responder.send(Message::Failure {
                code: FailureCode::PermissionDenied,
                text: "Cannot remove this file.",
            });
            let mut byte = [0];
            responder.port.read_exact(&mut byte).unwrap();
            assert_eq!(byte, [console_protocol::INTERRUPT]);
        });
        let output = device(&port, &["remove", REMOTE]);
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("Permission denied"));
    });
}

#[test]
fn the_command_line_reports_a_timeout_after_the_greeting() {
    let (mut responder, _terminal, port) = pseudo_terminal();
    thread::scope(|scope| {
        scope.spawn(move || {
            responder.greet();
            responder.expect(Message::Statistics { path: REMOTE });
            let mut byte = [0];
            responder.port.read_exact(&mut byte).unwrap();
            assert_eq!(byte, [console_protocol::INTERRUPT]);
        });
        let output = device(&port, &["stat", REMOTE]);
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("The device transfer timed out"));
    });
}
