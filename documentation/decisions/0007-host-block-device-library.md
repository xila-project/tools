# 0007. Expose the host block device driver as a library crate

- Status: Accepted
- Date: 2026-11-28
- Source: Recorded (https://github.com/xila-project/tools/pull/15, https://github.com/xila-project/tools/blob/main/AGENTS.md, https://github.com/xila-project/tools/blob/main/crates/host_block_device)
- Crates: host_block_device, image
- Review trigger: Core changes the block device contract, or a second consumer appears

## Context

The image engine and Platforms' std file drive both needed a host file-backed block device. Two copies would drift, and the stricter semantics (full transfers, bounds checks) would differ between callers.

## Decision

The host file-backed block device is the reusable library crate `xila-tools-host-block-device` (`FileDrive`). It keeps fixed geometry and the stricter semantics: reads and writes transfer the whole buffer (`read_exact` and `write_all`, retrying `Interrupted`), accesses beyond the file are refused and the file is never extended, `write_pattern` locks and seeks once and writes a 4 KiB stack buffer of the repeated pattern, block counts above `u32::MAX` are reported as `Size` instead of truncating, and NOR erase support (`with_flash_erase`) writes `0xFF` over whole blocks after checking the range. Access is serialized so concurrent users cannot interleave. `xila-tools-image` re-exports its `FileDrive`, and Platforms uses it for its std file drive. The dependency direction stays Tools to Platforms: Platforms depends on this crate, never the reverse.

## Impact on the design priorities

- RAM: a 4 KiB stack buffer for pattern writes instead of one write per pattern; no heap.
- Flash memory: no device impact.
- CPU time: fewer syscalls for pattern writes. Not measured.
- Security and stability: bounds checks and full transfers prevent partial block writes that LittleFS would reject; serialization prevents interleaved writes.
- Maintainability: one driver implementation for the image engine and the host drive.

## Alternatives that were rejected

- Keeping a private drive copy in each consumer: rejected; the semantics would drift.
- Extending the file on out-of-bounds writes: rejected; silent extension hides geometry bugs.

## Consequences

Callers create the files they drive; the driver only opens existing files with a chosen block size.

## References

- `crates/host_block_device`
- https://github.com/xila-project/tools/pull/15
