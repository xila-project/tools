use alloc::collections::{BTreeMap, BTreeSet};

use package_manifest::{Archive, PackageKey, RegistryEntry, SuitePublicKey, XilaVersion};

use super::*;

const DIRECTORY: &str = "/data/system/installation";
const ARCHIVE: &str = "/data/system/installation/archive.xpk";
const NAME: &str = "org.example.clock";
const RECORD: &str = "/configuration/system/packages/installed/org.example.clock.json";
const ENTRY: &str = "packages/org/example/clock/1.2.0+build.1.json";
const INSTALL: &str = "run package install /data/system/installation/archive.xpk --registry-files /data/system/installation";
const UPGRADE: &str = "run package upgrade /data/system/installation/archive.xpk --registry-files /data/system/installation";
const RECOVER: &str = "run package recover";

/// The files of a device, and what its programs do.
#[derive(Default)]
struct Device {
    files: BTreeMap<String, Vec<u8>>,
    directories: BTreeSet<String>,
    /// Path and rest of the present write.
    write: Option<(String, usize)>,
    /// Exit status and text of `package`, and whether it writes the record.
    package: (i32, &'static str, bool),
    /// The answer to a request that starts with this text.
    refusal: Option<(&'static str, FailureCode)>,
    /// The session ends at a request that starts with this text.
    end: Option<&'static str>,
    requests: Vec<String>,
}

impl Device {
    fn answer<T: Debug + PartialEq>(&mut self, board: &mut Board<T>, request: String) {
        let done: &[Message<'_>] = &[Message::Done];
        if !matches!(&*request, "data" | "end") {
            self.requests.push(request.clone());
        }
        if self.end.is_some_and(|text| request.starts_with(text)) {
            board.session.interrupt();
            return board.answer(&[]);
        }
        if let Some((text, code)) = self.refusal
            && request.starts_with(text)
        {
            return board.answer(&[failure(code)]);
        }
        let (kind, rest) = request.split_once(' ').unwrap_or((&request, ""));
        match kind {
            "list" => {
                if !self.directories.contains(rest) {
                    return board.answer(&[failure(FailureCode::NotFound)]);
                }
                let prefix = format!("{rest}/");
                let name = |path: &str| {
                    path.strip_prefix(&prefix)
                        .filter(|name| !name.contains('/'))
                        .map(ToOwned::to_owned)
                };
                let files: Vec<_> = self.files.keys().filter_map(|path| name(path)).collect();
                let directories = self.directories.iter().filter_map(|path| name(path));
                let directories: Vec<_> = directories.collect();
                let mut messages: Vec<_> = files.iter().map(|name| entry(name)).collect();
                messages.extend(directories.iter().map(|name| Message::Entry {
                    kind: EntryKind::Directory,
                    size: 0,
                    name,
                }));
                messages.push(Message::Done);
                board.answer(&messages);
            }
            "statistics" => match self.files.get(rest) {
                Some(content) => board.answer(&[Message::FileStatistics {
                    kind: EntryKind::File,
                    size: content.len() as u64,
                }]),
                None => board.answer(&[failure(FailureCode::NotFound)]),
            },
            "read" => {
                let content = &self.files[rest];
                board.answer(&[
                    Message::Data { data: content },
                    Message::DataEnd {
                        algorithm: HashAlgorithm::Sha256,
                        digest: Sha256::digest(content).into(),
                    },
                ]);
            }
            "write" => {
                let (path, size) = rest.split_once(' ').unwrap();
                assert!(self.directories.contains(path.rsplit_once('/').unwrap().0));
                self.files.insert(path.into(), Vec::new());
                self.write = Some((path.into(), size.parse().unwrap()));
                board.answer(done);
            }
            "data" => {
                let (path, _) = self.write.as_ref().unwrap();
                let data = core::mem::take(&mut board.data);
                self.files.get_mut(path).unwrap().extend(data);
                board.answer(done);
            }
            "end" => {
                let (path, size) = self.write.take().unwrap();
                assert_eq!(self.files[&path].len(), size);
                board.answer(done);
            }
            "remove" => {
                assert!(!rest.ends_with(".transfer"), "the device refuses {rest}");
                let is_used = |path: &&String| path.starts_with(&format!("{rest}/"));
                assert_eq!(self.files.keys().find(is_used), None);
                assert_eq!(self.directories.iter().find(is_used), None);
                assert!(self.files.remove(rest).is_some() || self.directories.remove(rest));
                board.answer(done);
            }
            "run" => {
                let (status, text) = self.run(rest);
                board.answer(&[
                    Message::Done,
                    Message::Data {
                        data: text.as_bytes(),
                    },
                    Message::Exited {
                        status,
                        output_size: text.len() as u32,
                    },
                ]);
            }
            _ => panic!("unexpected request {request}"),
        }
    }

    fn run(&mut self, command: &str) -> (i32, &'static str) {
        if let Some(path) = command.strip_prefix("command_line_shell -c mkdir ") {
            let (parent, _) = path.rsplit_once('/').unwrap();
            assert!(parent == "/data/system" || self.directories.contains(parent));
            assert!(self.directories.insert(path.into()), "{path}");
        } else if let Some(path) = command.strip_prefix("command_line_shell -c rm ") {
            assert!(self.files.remove(path).is_some(), "{path}");
        } else if command.starts_with("package ") {
            let (status, text, is_written) = self.package;
            if is_written {
                let archive = self.files.get(ARCHIVE).map_or(&b"Archive"[..], |file| file);
                let record = record_of(archive);
                self.files.insert(RECORD.into(), record);
            }
            return (status, text);
        }
        (0, "")
    }

    /// Do the complete procedure, and return its result and its steps.
    fn perform<T: Debug + PartialEq>(
        &mut self,
        procedure: Procedure<T>,
    ) -> (Result<T, Error>, Vec<Step>) {
        let mut board = Board::new(procedure);
        let mut steps = Vec::new();
        loop {
            if let Some(result) = board.result.take() {
                return (result, steps);
            }
            let step = board.procedure.step();
            if step != steps.last().copied() {
                steps.extend(step);
            }
            let request = board.request();
            assert_ne!(request, "nothing");
            self.answer(&mut board, request);
        }
    }

    fn install(&mut self, installation: Installation) -> Result<Installed, Error> {
        self.requests.clear();
        self.perform(install(installation)).0
    }

    /// The programs that the host started, without the directories.
    fn programs(&self) -> Vec<&str> {
        self.requests
            .iter()
            .map(String::as_str)
            .filter(|request| request.starts_with("run ") && !request.contains(" mkdir "))
            .collect()
    }

    /// No file of an installation stays on the device.
    #[track_caller]
    fn assert_clean(&self) {
        let files: Vec<_> = self.files.keys().filter(|path| *path != RECORD).collect();
        assert!(files.is_empty(), "{files:?}");
        assert!(self.directories.is_empty(), "{:?}", self.directories);
    }
}

fn hexadecimal(archive: &[u8]) -> String {
    let digest = Sha256::digest(archive);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn package_key() -> PackageKey {
    // The base point of the curve is a valid public key.
    let mut key = [0x66; 32];
    key[0] = 0x58;
    PackageKey::new(1, &SuitePublicKey::from_ed25519(&key)).unwrap()
}

/// The record of an application from the repository `xila`.
fn record_of(archive: &[u8]) -> Vec<u8> {
    let key = package_key().public_key;
    let key = format!(r#""package_key":{{"generation":1,"public_key":"{key}"}}"#);
    local_record_of(archive)
        .replace(r#""repository":null"#, r#""repository":"xila""#)
        .replace(r#""package_key":null"#, &key)
        .into_bytes()
}

fn local_record_of(archive: &[u8]) -> String {
    record(NAME).replace(&"a".repeat(64), &hexadecimal(archive))
}

fn registry_entry(name: &str, archive: &[u8]) -> Vec<u8> {
    let entry = RegistryEntry {
        schema: Some(package_manifest::REGISTRY_ENTRY_SCHEMA_URL.into()),
        format_version: package_manifest::REGISTRY_FORMAT_VERSION,
        name: name.into(),
        version: "1.2.0+build.1".into(),
        target: "wasm32-wasip1".into(),
        xila_version: XilaVersion::new(0, 1),
        capabilities: Vec::new(),
        metadata: None,
        package_key: package_key(),
        archive: Archive {
            url: "https://xila.example/clock.xpk".into(),
            sha256: hexadecimal(archive),
            size: archive.len() as u64,
        },
    };
    package_manifest::encode_registry_entry(&entry)
        .unwrap()
        .into_bytes()
}

fn installation() -> Installation {
    let archive = b"Archive".to_vec();
    Installation {
        registry_files: vec![
            ("root.json".into(), b"Root".to_vec()),
            ("root.json.sig".into(), b"Signature".to_vec()),
            (ENTRY.into(), registry_entry(NAME, &archive)),
        ],
        archive,
        repository: None,
        time: 1_798_545_600,
        allow_services: false,
    }
}

pub(super) fn procedure() -> Procedure<Installed> {
    install(installation())
}

fn device(status: i32, text: &'static str, is_written: bool) -> Device {
    Device {
        package: (status, text, is_written),
        ..Device::default()
    }
}

#[test]
fn a_new_application_is_installed() {
    let mut device = device(0, "Installed.\n", true);
    let (result, steps) = device.perform(install(installation()));
    let installed = result.unwrap();
    assert_eq!(installed.report, report("Installed."));
    assert_eq!(installed.application.name, NAME);
    assert_eq!(installed.application.origin.unwrap().version, "1.2.0");
    assert_eq!(
        device.programs(),
        [
            "run command_line_shell -c date --set 2026-12-29T12:00:00Z",
            INSTALL
        ]
    );
    let entry = registry_entry(NAME, b"Archive").len() as u64;
    let total = 4 + 9 + entry + 7;
    let send = |sent| Step::Send { sent, total };
    assert_eq!(
        steps,
        [
            Step::Prepare,
            send(0),
            send(4),
            send(13),
            send(13 + entry),
            Step::Install,
            Step::Finish
        ]
    );
    device.assert_clean();
}

#[test]
fn the_choices_of_the_person_are_options() {
    let mut device = device(0, "", true);
    let installation = Installation {
        repository: Some("xila".into()),
        allow_services: true,
        ..installation()
    };
    device.install(installation).unwrap();
    assert_eq!(
        device.programs()[1],
        format!("{INSTALL} --repository xila --allow-services")
    );
}

#[test]
fn an_application_that_the_device_has_is_updated() {
    let mut device = device(0, "Upgraded.", true);
    device.files.insert(RECORD.into(), record_of(b"Other"));
    let installed = device.install(installation()).unwrap();
    assert_eq!(installed.report, report("Upgraded."));
    assert_eq!(device.programs()[1], UPGRADE);
    device.assert_clean();
}

/// The command `package upgrade` refuses each of these. The first digest is the one of the
/// archive: no signature of a registry was checked for it.
#[test]
fn an_application_that_the_repository_cannot_update_gets_no_file() {
    let other = Installation {
        repository: Some("other".into()),
        ..installation()
    };
    for (record, installation, error) in [
        (
            local_record_of(b"Archive").into(),
            installation(),
            Error::LocalOrigin,
        ),
        (
            local_record_of(b"Other").into(),
            installation(),
            Error::LocalOrigin,
        ),
        (b"{".to_vec(), installation(), Error::UnknownOrigin),
        (
            record_of(b"Archive"),
            other.clone(),
            Error::OtherRepository("xila".into()),
        ),
        (
            record_of(b"Other"),
            other,
            Error::OtherRepository("xila".into()),
        ),
    ] {
        let mut device = device(0, "", true);
        device.files.insert(RECORD.into(), record);
        assert_eq!(device.install(installation), Err(error));
        assert_eq!(
            device.requests,
            [format!("statistics {RECORD}"), format!("read {RECORD}")]
        );
    }
}

/// The connection was lost during the last installation, so its files are on the device.
#[test]
fn an_archive_that_the_device_has_is_not_sent() {
    let mut present = device(0, "Nothing to recover.", false);
    present.files.insert(RECORD.into(), record_of(b"Archive"));
    present.directories.insert(DIRECTORY.into());
    present.files.insert(ARCHIVE.into(), b"Archive".to_vec());
    let installation_of_xila = Installation {
        repository: Some("xila".into()),
        ..installation()
    };
    present.install(installation_of_xila).unwrap();
    present.assert_clean();
    present.install(installation()).unwrap();
    assert_eq!(present.programs(), [RECOVER]);
    assert!(
        !present
            .requests
            .iter()
            .any(|text| text.starts_with("write"))
    );

    present.package = (1, "No service.", false);
    assert_eq!(
        present.install(installation()),
        Err(Error::Incomplete(report("No service.")))
    );
}

/// A name with `.transfer` is a file that the device did not receive completely.
#[test]
fn the_files_of_an_interrupted_installation_are_removed() {
    let leave = |device: &mut Device| {
        for path in ["", "/packages", "/packages/org"] {
            device.directories.insert(format!("{DIRECTORY}{path}"));
        }
        for path in ["root.json", "packages/org/clock.json.transfer"] {
            let path = format!("{DIRECTORY}/{path}");
            device.files.insert(path, b"Old".to_vec());
        }
    };
    let mut device = device(0, "", true);
    leave(&mut device);
    device.install(installation()).unwrap();
    device.assert_clean();

    leave(&mut device);
    assert_eq!(device.perform(recover()), (Ok(report("")), vec![]));
    device.assert_clean();

    // A file that stays could be of another archive.
    leave(&mut device);
    device.files.clear();
    device.refusal = Some(("remove", FailureCode::PermissionDenied));
    let result = device.install(installation());
    assert_eq!(result, Err(refused(FailureCode::PermissionDenied)));
}

#[test]
fn an_error_of_the_command_is_the_result() {
    let error = |problem| {
        Err(Error::Package {
            problem,
            report: report("Text"),
        })
    };
    for (status, problem) in [(7, Problem::ConsentNeeded), (5, Problem::NotTrusted)] {
        let mut refused = device(status, "Text", false);
        assert_eq!(refused.install(installation()), error(problem));
        refused.assert_clean();

        // The device keeps the earlier version.
        refused.files.insert(RECORD.into(), record_of(b"Other"));
        assert_eq!(refused.install(installation()), error(problem));
        refused.assert_clean();
    }

    let mut incomplete = device(1, "Text", true);
    assert_eq!(
        incomplete.install(installation()),
        Err(Error::Incomplete(report("Text")))
    );
    incomplete.assert_clean();

    // Another session removed the application, or installed another version.
    let mut other = device(0, "Text", false);
    assert_eq!(other.install(installation()), Err(Error::OtherArchive));
    other.files.insert(RECORD.into(), record_of(b"Other"));
    assert_eq!(other.install(installation()), Err(Error::OtherArchive));
}

/// Nothing stays on the device, and `package` does not start.
#[test]
fn an_error_before_the_installation_removes_the_files() {
    let failed = || refused(FailureCode::Failed);
    let denied = || refused(FailureCode::PermissionDenied);
    let not_stored = || Error::NotStored(report("Text"));
    let organization = "run command_line_shell -c mkdir /data/system/installation/packages/org";
    let root = "write /data/system/installation/root.json";
    for (request, code, error) in [
        ("write", FailureCode::NoSpace, not_stored()),
        ("data", FailureCode::NoSpace, not_stored()),
        ("end", FailureCode::NoSpace, not_stored()),
        // An older firmware has no code for a full storage.
        ("write", FailureCode::Failed, not_stored()),
        (root, FailureCode::Failed, not_stored()),
        ("data", FailureCode::Failed, not_stored()),
        ("end", FailureCode::Failed, not_stored()),
        (root, FailureCode::PermissionDenied, denied()),
        (organization, FailureCode::Failed, failed()),
    ] {
        let mut device = Device {
            refusal: Some((request, code)),
            ..device(0, "", true)
        };
        let (result, steps) = device.perform(install(installation()));
        assert_eq!(result, Err(error));
        assert!(!steps.contains(&Step::Install));
        assert_eq!(steps.last(), Some(&Step::Finish));
        assert!(!device.requests.iter().any(|text| text.contains("package ")));
        device.assert_clean();
    }
}

#[test]
fn the_names_of_the_old_files_are_checked() {
    for name in ["", ".", "..", "a/b", "a b", "a;b", "a\nb", "$a", "é"] {
        let mut board = Board::new(recover());
        board.expect(RECOVER);
        board.answer(&[
            Message::Done,
            Message::Exited {
                status: 0,
                output_size: 0,
            },
        ]);
        board.expect(&format!("list {DIRECTORY}"));
        board.answer(&[entry(name), entry("root.json"), Message::Done]);
        board.expect_result(Ok(report("")));
    }
    let mut device = device(0, "", true);
    let path = format!("{DIRECTORY}/a b");
    device.directories.insert(DIRECTORY.into());
    device.files.insert(path.clone(), Vec::new());
    assert_eq!(
        device.install(installation()),
        Err(Error::InvalidEntry(path))
    );
}

/// Another session removes a directory during the removal.
#[test]
fn a_directory_that_is_missing_does_not_end_the_removal() {
    let mut board = Board::new(recover());
    board.expect(RECOVER);
    board.answer(&[
        Message::Done,
        Message::Exited {
            status: 0,
            output_size: 0,
        },
    ]);
    let directory = |name| Message::Entry {
        kind: EntryKind::Directory,
        size: 0,
        name,
    };
    board.expect(&format!("list {DIRECTORY}"));
    board.answer(&[directory("packages"), directory("roots"), Message::Done]);
    board.expect(&format!("list {DIRECTORY}/packages"));
    board.answer(&[failure(FailureCode::NotFound)]);
    board.expect(&format!("list {DIRECTORY}/roots"));
    board.answer(&[entry("1.json"), Message::Done]);
    for path in ["/roots/1.json", "/roots", "/packages", ""] {
        board.expect(&format!("remove {DIRECTORY}{path}"));
        // The other session also removes a part of the rest.
        board.answer(&[match path {
            "/packages" | "/roots/1.json" => failure(FailureCode::NotFound),
            _ => Message::Done,
        }]);
    }
    board.expect_result(Ok(report("")));
}

/// The device writes nothing while it checks a large archive.
#[test]
fn each_program_has_its_time_limit() {
    let mut device = device(0, "", true);
    for (program, limit) in [
        ("run command_line_shell -c date", 30),
        ("run command_line_shell -c mkdir", 30),
        ("run package install", 600),
    ] {
        let mut board = Board::new(install(installation()));
        loop {
            let request = board.request();
            if request.starts_with(program) {
                break;
            }
            device.answer(&mut board, request);
        }
        board.answer(&[Message::Done]);
        board.advance(Duration::from_secs(limit - 1));
        assert_eq!(board.result, None);
        board.advance(Duration::from_secs(limit));
        assert_eq!(
            board.result,
            Some(Err(Error::NoResult(console::Error::NoAnswer)))
        );
        device.files.clear();
        device.directories.clear();
    }
}

/// For example when the clock of this computer is before the build of the firmware.
#[test]
fn a_device_that_refuses_the_clock_gets_no_file() {
    let mut board = Board::new(install(installation()));
    board.expect(&format!("statistics {RECORD}"));
    board.answer(&[failure(FailureCode::NotFound)]);
    board.expect("run command_line_shell -c date --set 2026-12-29T12:00:00Z");
    board.answer(&[
        Message::Done,
        Message::Data { data: b"Text" },
        Message::Exited {
            status: 1,
            output_size: 4,
        },
    ]);
    board.expect_no_files();
    board.expect_result(Err(Error::Preparation(report("Text"))));
}

#[test]
fn a_lost_connection_during_the_installation_is_not_a_refusal() {
    let install = |request| {
        let mut device = Device {
            end: Some(request),
            ..device(0, "", true)
        };
        device.install(installation())
    };
    let closed = console::Error::Closed;
    assert_eq!(install(INSTALL), Err(Error::NoResult(closed.clone())));
    // The device did not start to change the application.
    assert_eq!(install("write"), Err(Error::Session(closed.clone())));
    assert_eq!(install("statistics"), Err(Error::Session(closed)));
}

/// The command succeeded, and the connection is lost before the record.
#[test]
fn an_installation_that_is_not_checked_has_no_result() {
    let mut board = Board::new(install(installation()));
    let mut device = device(0, "", true);
    loop {
        let request = board.request();
        if board.procedure.step() == Some(Step::Finish) {
            device.end = Some("statistics");
        }
        device.answer(&mut board, request);
        if let Some(result) = board.result.take() {
            assert_eq!(result, Err(Error::NoResult(console::Error::Closed)));
            return;
        }
    }
}

#[test]
fn only_the_necessary_files_are_sent() {
    let mut device = device(0, "", true);
    let mut installation = installation();
    let necessary = [
        "index.json",
        "index.json.sig",
        "packages/org/example/clock/1.2.0+build.1.json.sig",
        "roots/2.json",
        "roots/2.json.sig",
        "rotations/org/example/clock/2.json",
        "rotations/org/example/clock/2.json.sig",
    ];
    let other = [
        "",
        "/root.json",
        "../root.json",
        "README.md",
        "archive.xpk",
        "packages/org/example/clock/1.1.0.json",
        "packages/org/example/second/1.2.0.json",
        "packages//clock.json",
        "roots/..",
        "roots/",
        "roots/a/1.json",
        "roots/a b",
        "roots/a;b",
        "roots/a\nb",
        "rotations/org/example/second/2.json",
        "rotations/org/example/clock/second/2.json",
    ];
    for path in necessary.iter().chain(&other) {
        let content = b"Content".to_vec();
        installation.registry_files.push(((*path).into(), content));
    }
    device.install(installation).unwrap();
    let mut sent: Vec<_> = device
        .requests
        .iter()
        .filter_map(|request| request.strip_prefix("write /data/system/installation/"))
        .map(|request| request.split_once(' ').unwrap().0)
        .collect();
    sent.sort_unstable();
    let mut expected = necessary.to_vec();
    expected.extend(["archive.xpk", "root.json", "root.json.sig", ENTRY]);
    expected.sort_unstable();
    assert_eq!(sent, expected);
    device.assert_clean();
}

#[test]
fn an_installation_that_cannot_be_correct_sends_no_request() {
    let check = |installation, error| {
        Board::new(install(installation)).expect_result(Err(error));
    };
    for name in ["", "--allow-untrusted", "a b", "Xila", &"a".repeat(65)] {
        let installation = Installation {
            repository: Some(name.into()),
            ..installation()
        };
        check(installation, Error::InvalidRepository(name.into()));
    }

    // 2026 to 9999.
    for time in [i64::MIN, 0, 1_767_225_599, 253_402_300_800, i64::MAX] {
        let installation = Installation {
            time,
            ..installation()
        };
        check(installation, Error::InvalidTime);
    }

    // The archive is not the one of the entry.
    let other = Installation {
        archive: b"Other".to_vec(),
        ..installation()
    };
    check(other, Error::NoEntry);

    let mut several = installation();
    let second = registry_entry("org.example.second", b"Archive");
    let path = "packages/org/example/second/1.2.0+build.1.json";
    several.registry_files.push((path.into(), second));
    check(several, Error::SeveralEntries);
}

/// Each text tells what to do, and has the text of the device only when there is one.
#[test]
fn each_error_has_a_text_for_a_person() {
    let empty = || report("");
    let missing = Report {
        text: String::new(),
        is_complete: false,
    };
    let package = |status, report| Error::Package {
        problem: Problem::new(status),
        report,
    };
    for (error, end) in [
        (Error::InvalidRepository("a b".into()), "of a repository."),
        (Error::InvalidEntry("/a/b c".into()), "Remove the file."),
        (Error::InvalidTime, "Set it, then try again."),
        (Error::NoEntry, "or update this tool."),
        (Error::SeveralEntries, "for this archive."),
        (Error::UnknownOrigin, "The data of its users stays."),
        (Error::LocalOrigin, "The data of its users stays."),
        (Error::OtherRepository("xila".into()), "install it again."),
        (Error::NotSupported("package"), "the command `package`."),
        (Error::Preparation(report("Text")), "The device says: Text"),
        (Error::NotStored(report("Text")), "The device says: Text"),
        (Error::NotStored(empty()), "remove an application."),
        (Error::Incomplete(empty()), "is not complete."),
        (Error::OtherArchive, "Try again."),
        (Error::NotRestarted(report("Text")), "The device says: Text"),
        (Error::InvalidSetting(Setting::TimeZone), "is not valid."),
        (
            Error::InvalidSetting(Setting::TimeServers),
            "at most 253 characters.",
        ),
        (Error::InvalidSetting(Setting::HostName), "at each end."),
        (Error::InvalidSetting(Setting::WifiName), "no line break."),
        (
            Error::InvalidSetting(Setting::WifiPassword),
            "64 hexadecimal digits.",
        ),
        (package(4, empty()), "Get the registry files again."),
        (package(6, empty()), "or update the firmware."),
        (package(1, missing), "(The text is missing.)"),
    ] {
        let text = format!("{error}");
        assert!(text.ends_with(end), "{text}");
    }
}
