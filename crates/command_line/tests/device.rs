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

    fn greet(&mut self) {
        self.expect(Message::Hello { version: VERSION });
        self.text(b"Console log ");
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
            responder.text(b"First line\r\n");
            responder.send(Message::Done);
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
        let download = [
            "--pseudo-terminal",
            "pull",
            REMOTE,
            downloaded.to_str().unwrap(),
        ];
        successful(device(&port, &download));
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
        device(missing.to_str().unwrap(), &["stat", REMOTE]),
        "Cannot open",
    );
    let (mut responder, _terminal, port) = pseudo_terminal();
    failed(device(&port, &["stat", REMOTE]), "start 'transfer serve'");
    responder.expect(Message::Hello { version: VERSION });
    thread::scope(|scope| {
        let worker = scope.spawn(move || {
            responder.expect(Message::Hello { version: VERSION });
            responder.send(Message::Done);
            responder.greet();
            responder.interrupt();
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
        let stat = ["stat", REMOTE];
        let push = ["push", scratch.path().to_str().unwrap(), REMOTE];
        failed(device(&port, &stat), "Cannot start the transfer session");
        failed(device(&port, &push), "must be a regular file");
        failed(device(&port, &["remove", REMOTE]), "Permission denied");
        failed(device(&port, &stat), "The device transfer timed out");
        worker.join().unwrap();
    });
}
