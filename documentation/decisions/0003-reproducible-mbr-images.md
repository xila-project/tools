# 0003. Build reproducible MBR disk images on 512-byte blocks

- Status: Accepted
- Date: 2026-11-21
- Source: Recorded (https://github.com/xila-project/tools/pull/1, https://github.com/xila-project/tools/blob/main/README.md, https://github.com/xila-project/tools/blob/main/crates/image)
- Crates: image, host_block_device
- Review trigger: the firmware mounts images differently, or a seed hash mismatches

## Context

The MBR layout with the Xila signature originates in the earlier monorepository (core pull request #81, 2025-07-01, commit 1ef218fc); this crate owns the host-side image writer that produces it.

The native and browser development environments boot from a disk image. The image must be reproducible (the same inputs give the same bytes), must match what the firmware mounts, and must never silently replace an existing file, because a wrong path could destroy a developer's disk.

## Decision

`xila image build` creates a raw disk with the Xila MBR signature and one Xila partition, with LittleFS on 512-byte blocks. The default image is 16 MiB; sizes run from `MINIMUM_SIZE` (1,049,600 bytes) to `2^32 - 1` blocks. The build is byte-for-byte reproducible: verified by SHA-256 against the previous `fs_image` tool from Platforms. The build exclusively creates its output: an existing output file is never replaced, and an incomplete output is removed on failure. After building, the tool remounts the image and verifies the imported contents and metadata. Importing a directory ignores host ownership and timestamps, so the image depends only on the content. File modes are fixed: directories 0755, executables and libraries 0555, other files 0644.

## Impact on the design priorities

- RAM: the image is written through the file-backed drive; no whole-image buffer. Not measured.
- Flash memory: no device impact; the image format matches the firmware's mount.
- CPU time: one write pass plus one verify pass. Not measured.
- Security and stability: exclusive create and removal of incomplete outputs prevent data loss and half-written disks; reproducibility lets CI compare images by hash.
- Maintainability: the layout lives in one library used by Platforms' seed tooling.

## Alternatives that were rejected

- Replacing an existing output after a confirmation: rejected; a script must never overwrite a disk image silently or interactively.
- Non-reproducible images with host timestamps: rejected; reproducibility is what makes seed images verifiable.

## Consequences

Platforms compares its seed images by SHA-256 in CI. Raw flash-partition images use a different layout (record 0006).

## References

- `crates/image`
- README section "File system images"
- https://github.com/xila-project/tools/pull/1
- https://github.com/xila-project/core/pull/81
