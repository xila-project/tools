# 0003. Build reproducible MBR disk images on 512-byte blocks

- Status: Accepted
- Date: 2026-11-21
- Source: Recorded (https://github.com/xila-project/tools/pull/1, https://github.com/xila-project/tools/blob/main/README.md, https://github.com/xila-project/tools/blob/main/crates/image)
- Crates: image, host_block_device
- Review trigger: the firmware mounts images differently, or a seed hash mismatches

## Context

The Master Boot Record (MBR) layout with the Xila signature originates in the earlier monorepository (core pull request #81, 2025-07-01, commit 1ef218fc). This crate owns the host-side image writer that produces it.

The native and browser development environments boot from a disk image. The image must be reproducible (the same inputs give the same bytes). It must match what the firmware mounts. It must never silently replace an existing file. A wrong path could destroy a developer's disk.

## Decision

`xila image build` creates a raw disk with the Xila MBR signature and one Xila partition, with LittleFS on 512-byte blocks. The default image is 16 MiB. Sizes run from `MINIMUM_SIZE` (1,049,600 bytes) to `2^32 - 1` blocks. The build is byte-for-byte reproducible. It is verified by SHA-256 against the previous `fs_image` tool from Platforms. platforms#105 confirmed it after adopting this library: the native and browser seed images built with `xila-tools-image` were byte-for-byte identical to the ones built with the previous `fs_image` engine (native SHA-256 b29a0575f5d594abb626fe994e0b792b741cf80e8aaf39d7d8697e1b0b36c79c, browser SHA-256 724acf0fb131af3c5134030d5f65edaac7f1fe31fa3cda21bc55438b04d4cdfb). The build exclusively creates its output. An existing output file is never replaced. An incomplete output is removed on failure. After building, the tool remounts the image and verifies the imported contents and metadata. Importing a directory ignores host ownership and timestamps. The image depends only on the content. File modes are fixed. Directories are 0755. Executables and libraries are 0555. Other files are 0644.

## Impact on the design priorities

- RAM: the image is written through the file-backed drive. No whole-image buffer. Not measured.
- Flash memory: no device impact. The image format matches the firmware's mount.
- CPU time: one write pass plus one verify pass. Not measured.
- Security and stability: exclusive create and removal of incomplete outputs prevent data loss and half-written disks. Reproducibility lets continuous integration (CI) compare images by hash.
- Maintainability: the layout lives in one library used by Platforms' seed tooling.

## Alternatives that were rejected

- Replacing an existing output after a confirmation: rejected. A script must never overwrite a disk image silently or interactively.
- Non-reproducible images with host timestamps: rejected. Reproducibility is what makes seed images verifiable.

## Consequences

Platforms compares its seed images by SHA-256 in CI. Raw flash-partition images use a different layout (record 0006).

## References

- `crates/image`.
- README section "File system images".
- https://github.com/xila-project/tools/pull/1.
- https://github.com/xila-project/core/pull/81.
- [Adopt xila-tools-image in Platforms' fs_image wrapper (byte-identical seeds)](https://github.com/xila-project/platforms/pull/105).
