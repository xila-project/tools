//! End-to-end tests of `xila firmware`, which embeds the firmware commands of
//! `package_manager`.
#![cfg(feature = "firmware-update")]

use std::{fs, path::Path, process::Command};

fn run(directory: &Path, arguments: &[&str], success: bool) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_xila"))
        .current_dir(directory)
        .args(arguments)
        .output()
        .unwrap();
    assert_eq!(
        output.status.success(),
        success,
        "{arguments:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn firmware_update_files_are_created_signed_inspected_and_verified() {
    let directory =
        std::env::temp_dir().join(format!("xila-tools-firmware-{}", std::process::id()));
    let _ = fs::remove_dir_all(&directory);
    fs::create_dir_all(directory.join("firmware-keys")).unwrap();

    for (seed, public) in [
        ("root.seed", "root.pub"),
        ("repository.seed", "repository.pub"),
        ("firmware.seed", "firmware-keys/release.pub"),
    ] {
        run(
            &directory,
            &["package", "key", "generate", seed, public],
            true,
        );
    }
    run(
        &directory,
        &[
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
        ],
        true,
    );

    // A binary partition table as `nanoflash layout write` creates it.
    let mut partition_table = vec![0xFF; 3072];
    partition_table[..4].copy_from_slice(&[0xAA, 0x50, 0x00, 0x10]);
    fs::write(directory.join("partition-table.bin"), &partition_table).unwrap();

    let image = vec![0xA5; 4097];
    fs::write(directory.join("application.bin"), &image).unwrap();

    run(
        &directory,
        &[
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
        ],
        true,
    );
    let unsigned_info = run(&directory, &["firmware", "inspect", "unsigned.xfu"], true);
    assert!(
        unsigned_info.contains("Signature unsigned"),
        "{unsigned_info}"
    );
    assert!(
        unsigned_info.contains("Board wt32-sc01-plus"),
        "{unsigned_info}"
    );
    assert!(
        unsigned_info.contains("Partition table SHA-256"),
        "{unsigned_info}"
    );

    run(
        &directory,
        &[
            "firmware",
            "sign",
            "unsigned.xfu",
            "signed.xfu",
            "--signing-key",
            "firmware.seed",
        ],
        true,
    );
    let signed_info = run(&directory, &["firmware", "inspect", "signed.xfu"], true);
    assert!(
        signed_info.contains("Signature unverified"),
        "{signed_info}"
    );

    let verified = run(
        &directory,
        &[
            "firmware",
            "verify",
            "signed.xfu",
            "--root",
            "root.json",
            "--root-public-key",
            "root.pub",
            "--minimum-root-version",
            "1",
            "--board",
            "wt32-sc01-plus",
            "--partition-table",
            "partition-table.bin",
            "--minimum-security-version",
            "1",
            "--slot-size",
            "6291456",
            "--output",
            "verified.bin",
        ],
        true,
    );
    assert!(verified.contains("wt32-sc01-plus"), "{verified}");
    assert_eq!(fs::read(directory.join("verified.bin")).unwrap(), image);

    // A wrong board identifier must be refused.
    run(
        &directory,
        &[
            "firmware",
            "verify",
            "signed.xfu",
            "--root",
            "root.json",
            "--root-public-key",
            "root.pub",
            "--minimum-root-version",
            "1",
            "--board",
            "wt32-sc01",
            "--partition-table",
            "partition-table.bin",
            "--minimum-security-version",
            "1",
            "--slot-size",
            "6291456",
        ],
        false,
    );

    let _ = fs::remove_dir_all(&directory);
}
