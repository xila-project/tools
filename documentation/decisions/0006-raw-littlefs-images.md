# 0006. Build raw LittleFS images with a chosen block size for flash partitions

- Status: Accepted
- Date: 2026-11-22
- Source: Recorded (https://github.com/xila-project/tools/issues/7, https://github.com/xila-project/tools/pull/8, https://github.com/xila-project/tools/blob/main/README.md)
- Crates: image, host_block_device
- Review trigger: a board mounts its partition with different LittleFS options

## Context

Flash-based boards mount a raw flash partition directly as a block device: no MBR, the flash erase size as the block size (4096 bytes on the WT32-SC01 Plus), and as many blocks as the partition holds. LittleFS records the block size and count in its superblock and refuses any other geometry, so MBR images on 512-byte blocks cannot be mounted there, and the firmware would format the partition instead, losing the seeded shortcuts and registry.

## Decision

The image geometry is a parameter of the engine. `Layout::Mbr` (the default of `build` and `build_profile`) keeps the Xila MBR on 512-byte blocks. `Layout::Raw` formats LittleFS on the whole image with no MBR and no signature check, for an image written straight to a flash partition. The block size is a power of two from 512 to 65536; the image size must be a multiple of the block size and hold at least two blocks, and for a partition it must equal the partition size. A raw image starts erased (every byte `0xFF`) and the drive erases blocks to `0xFF`, so the image holds exactly what LittleFS leaves on NOR flash (LittleFS 2.9 keeps a checksum of the bytes after each commit; programming over `0x00` would fail on flash). Raw images use the firmware's LittleFS options: cache 256 and block cycles 500. `xila image build --layout raw --block-size 4096` exposes this; default images stay byte-for-byte unchanged.

## Impact on the design priorities

- RAM: the image is streamed through the block device; no whole-image buffer. Not measured.
- Flash memory: the raw image matches the partition, so no reformat on first boot and no lost seed.
- CPU time: one format pass plus one verify pass. Not measured.
- Security and stability: the 0xFF erase model prevents commit failures on real flash (tested with a drive that rejects writes setting bits back to 1); geometry validation happens before anything is created.
- Maintainability: one engine with two layouts; `Geometry` and `Layout` are public so Platforms passes its partition geometry.

## Alternatives that were rejected

- Keeping only the MBR layout and letting the firmware format the partition: rejected; the seeded shortcuts and registry would be lost, and startup must install nothing.
- Erasing to `0x00` like the host file does: rejected; NOR flash cannot clear bits back to 1, so LittleFS commits would fail.

## Consequences

Platforms adds a `wt32-sc01-plus` profile and writes the raw image at the `storage` partition offset with an opt-in task that warns it erases the partition.

## References

- `crates/image/src/` (`Layout`, `Geometry`)
- README section "File system images"
- https://github.com/xila-project/tools/issues/7
- https://github.com/xila-project/tools/pull/8
