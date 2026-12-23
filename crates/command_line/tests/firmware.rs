//! End-to-end tests of `xila firmware`, which embeds the firmware commands of
//! `package_manager`. Each test creates its own keys.
#![cfg(feature = "firmware_update")]

use std::{fs, path::Path, process::Command};
use tempfile::TempDir;

/// Length of the manifest before the image in an update file.
const MANIFEST_LENGTH: usize = 192;
/// Length of the private part of an Ed25519 seed file, after its header.
const SEED_LENGTH: usize = 32;
const SEEDS: [&str; 4] = [
    "root.seed",
    "repository.seed",
    "firmware.seed",
    "other.seed",
];

struct Workspace(TempDir);

impl Workspace {
    /// Keys, a signed root that delegates `firmware.seed`, a partition table
    /// and an unsigned update.
    fn new() -> Self {
        let workspace = Self(tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap());
        fs::create_dir(workspace.path().join("firmware-keys")).unwrap();
        for (seed, public) in SEEDS.into_iter().zip([
            "root.pub",
            "repository.pub",
            "firmware-keys/release.pub",
            "other.pub",
        ]) {
            workspace.succeed(&["package", "key", "generate", seed, public]);
        }
        workspace.succeed(&[
            "package",
            "registry",
            "root",
            "root.seed",
            "root",
            "repository.pub",
            "repository",
            "1",
            "root.json",
            "--firmware-keys",
            "firmware-keys",
        ]);
        // A binary partition table as `nanoflash layout write` creates it.
        let mut table = vec![0xFF; 3072];
        table[..4].copy_from_slice(&[0xAA, 0x50, 0x00, 0x10]);
        workspace.write("partition-table.bin", &table);
        table[4] = 0;
        workspace.write("other-table.bin", &table);
        workspace.write("application.bin", &[0xA5; 4097]);
        workspace.succeed(&[
            "firmware",
            "create",
            "application.bin",
            "unsigned.xfu",
            "--board",
            "wt32-sc01-plus",
            "--partition-table",
            "partition-table.bin",
            "--xila-version",
            "0.1.3",
            "--security-version",
            "1",
        ]);
        workspace
    }

    fn path(&self) -> &Path {
        self.0.path()
    }

    fn read(&self, name: &str) -> Vec<u8> {
        fs::read(self.path().join(name)).unwrap()
    }

    fn write(&self, name: &str, bytes: &[u8]) {
        fs::write(self.path().join(name), bytes).unwrap();
    }

    /// Run `xila`. Return whether it succeeded, and its output and errors.
    /// No command may print a private seed.
    fn run(&self, arguments: &[&str]) -> (bool, String) {
        let output = Command::new(env!("CARGO_BIN_EXE_xila"))
            .current_dir(self.path())
            .args(arguments)
            .output()
            .unwrap();
        let printed = [output.stdout, output.stderr].concat();
        let text = String::from_utf8_lossy(&printed).into_owned();
        for name in SEEDS {
            let Ok(file) = fs::read(self.path().join(name)) else {
                continue;
            };
            let seed = &file[file.len() - SEED_LENGTH..];
            let hexadecimal: String = seed.iter().map(|byte| format!("{byte:02x}")).collect();
            assert!(!printed.windows(SEED_LENGTH).any(|bytes| bytes == seed));
            assert!(!text.to_lowercase().contains(&hexadecimal));
        }
        (output.status.success(), text)
    }

    fn succeed(&self, arguments: &[&str]) -> String {
        let (succeeded, text) = self.run(arguments);
        assert!(succeeded, "{arguments:?}: {text}");
        text
    }

    fn sign(&self, input: &str, output: &str, seed: &str) -> (bool, String) {
        self.run(&["firmware", "sign", input, output, "--signing-key", seed])
    }

    /// Verify `input` and extract its image to `verified.bin`.
    fn verify(&self, input: &str, pin: &str, board: &str, table: &str) -> (bool, String) {
        self.run(&[
            "firmware",
            "verify",
            input,
            "--root",
            "root.json",
            "--root-public-key",
            pin,
            "--minimum-root-version",
            "1",
            "--board",
            board,
            "--partition-table",
            table,
            "--minimum-security-version",
            "1",
            "--slot-size",
            "6291456",
            "--output",
            "verified.bin",
        ])
    }
}

#[test]
fn firmware_update_files_are_created_signed_inspected_and_verified() {
    let workspace = Workspace::new();
    let fields = workspace.succeed(&["firmware", "inspect", "unsigned.xfu"]);
    for expected in [
        "Signature unsigned",
        "Board wt32-sc01-plus",
        "Partition table SHA-256",
    ] {
        assert!(fields.contains(expected), "{fields}");
    }

    let (signed, text) = workspace.sign("unsigned.xfu", "signed.xfu", "firmware.seed");
    assert!(signed, "{text}");
    let fields = workspace.succeed(&["firmware", "inspect", "signed.xfu"]);
    assert!(fields.contains("Signature unverified"), "{fields}");

    let (verified, text) = workspace.verify(
        "signed.xfu",
        "root.pub",
        "wt32-sc01-plus",
        "partition-table.bin",
    );
    assert!(verified, "{text}");
    assert!(text.contains("wt32-sc01-plus"), "{text}");
    assert_eq!(
        workspace.read("verified.bin"),
        workspace.read("application.bin")
    );
}

#[test]
fn verify_refuses_another_board_key_or_content() {
    let workspace = Workspace::new();
    for (output, seed) in [
        ("signed.xfu", "firmware.seed"),
        ("other-key.xfu", "other.seed"),
    ] {
        let (signed, text) = workspace.sign("unsigned.xfu", output, seed);
        assert!(signed, "{text}");
    }
    let signed = workspace.read("signed.xfu");
    // The last byte of the image, and the first byte of the board identifier.
    let board = signed
        .windows(14)
        .position(|bytes| bytes == b"wt32-sc01-plus")
        .unwrap();
    assert!(board < MANIFEST_LENGTH);
    for (name, offset) in [
        ("changed-image.xfu", signed.len() - 1),
        ("changed-manifest.xfu", board),
    ] {
        let mut changed = signed.clone();
        changed[offset] ^= 1;
        workspace.write(name, &changed);
    }
    workspace.write("truncated.xfu", &signed[..signed.len() - 1]);

    let (board, table) = ("wt32-sc01-plus", "partition-table.bin");
    for (input, pin, board, table) in [
        ("signed.xfu", "root.pub", "wt32-sc01", table),
        ("signed.xfu", "root.pub", board, "other-table.bin"),
        ("signed.xfu", "other.pub", board, table),
        ("other-key.xfu", "root.pub", board, table),
        ("unsigned.xfu", "root.pub", board, table),
        ("changed-image.xfu", "root.pub", board, table),
        ("changed-manifest.xfu", "root.pub", board, table),
        ("truncated.xfu", "root.pub", board, table),
    ] {
        let (verified, text) = workspace.verify(input, pin, board, table);
        assert!(!verified, "{input} {pin} {board} {table}");
        assert!(text.starts_with("xila: "), "{text}");
        assert!(!workspace.path().join("verified.bin").exists(), "{input}");
    }
    // Only the listed difference caused each refusal.
    let (verified, text) = workspace.verify("signed.xfu", "root.pub", board, table);
    assert!(verified, "{text}");
}

#[test]
fn a_failed_signature_leaves_no_file() {
    let workspace = Workspace::new();
    let mut changed = workspace.read("unsigned.xfu");
    *changed.last_mut().unwrap() ^= 1;
    workspace.write("changed.xfu", &changed);
    workspace.write("damaged.seed", b"not a seed");
    let before = fs::read_dir(workspace.path()).unwrap().count();
    for (input, seed) in [
        ("changed.xfu", "firmware.seed"),
        ("unsigned.xfu", "damaged.seed"),
        ("unsigned.xfu", "missing.seed"),
        ("unsigned.xfu", "firmware-keys/release.pub"),
    ] {
        let (signed, _) = workspace.sign(input, "signed.xfu", seed);
        assert!(!signed, "{input} {seed}");
        // Neither the output nor a temporary file.
        let after = fs::read_dir(workspace.path()).unwrap().count();
        assert_eq!(after, before, "{input} {seed}");
    }

    // An existing file is not replaced.
    workspace.write("signed.xfu", b"existing");
    let (signed, _) = workspace.sign("unsigned.xfu", "signed.xfu", "firmware.seed");
    assert!(!signed);
    assert_eq!(workspace.read("signed.xfu"), b"existing");
}
