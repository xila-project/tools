# 0006. Build raw LittleFS images with a chosen block size for flash partitions

- Status: Accepted
- Date: 2026-11-22
- Source: Recorded (https://github.com/xila-project/tools/issues/7, https://github.com/xila-project/tools/pull/8, https://github.com/xila-project/tools/blob/main/README.md)
- Crates: image, host_block_device
- Review trigger: a board mounts its partition with different LittleFS options

## Context

Flash-based boards mount a raw flash partition directly as a block device. There is no Master Boot Record (MBR). The block size is the flash erase size (4096 bytes on the WT32-SC01 Plus). The image holds as many blocks as the partition holds. LittleFS records the block size and count in its superblock. It refuses any other geometry. MBR images on 512-byte blocks cannot be mounted there. The firmware would format the partition instead. The seeded shortcuts and registry would be lost.

## Decision

The image geometry is a parameter of the engine. `Layout::Mbr` (the default of `build` and `build_profile`) keeps the Xila MBR on 512-byte blocks. `Layout::Raw` formats LittleFS on the whole image with no MBR and no signature check, for an image written straight to a flash partition. The block size is a power of two from 512 to 65536. The image size must be a multiple of the block size. It must hold at least two blocks. For a partition it must equal the partition size. A raw image starts erased (every byte `0xFF`). The drive erases blocks to `0xFF`. The image holds exactly what LittleFS leaves on NOR flash. LittleFS 2.9 keeps a checksum of the bytes after each commit. Programming over `0x00` would fail on flash. Raw images use the firmware's LittleFS options, with cache 256 and block cycles 500. `xila image build --layout raw --block-size 4096` exposes this. Default images stay byte-for-byte unchanged.

## Impact on the design priorities

- RAM: the image is streamed through the block device. No whole-image buffer. Not measured.
- Flash memory: the raw image matches the partition. No reformat happens on first boot. No seed is lost.
- CPU time: one format pass plus one verify pass. Not measured.
- Security and stability: the 0xFF erase model prevents commit failures on real flash. It was tested with a drive that rejects writes setting bits back to 1. Geometry validation happens before anything is created.
- Maintainability: one engine with two layouts. `Geometry` and `Layout` are public. Platforms passes its partition geometry.

## Alternatives that were rejected

- Keeping only the MBR layout and letting the firmware format the partition: rejected. The seeded shortcuts and registry would be lost. Startup must install nothing.
- Erasing to `0x00` like the host file does: rejected. NOR flash cannot clear bits back to 1. LittleFS commits would fail.

## Consequences

Platforms adds a `wt32-sc01-plus` profile and writes the raw image at the `storage` partition offset with an opt-in task that warns it erases the partition.

## References

- `crates/image/src/` (`Layout`, `Geometry`).
- README section "File system images".
- https://github.com/xila-project/tools/issues/7.
- https://github.com/xila-project/tools/pull/8.
