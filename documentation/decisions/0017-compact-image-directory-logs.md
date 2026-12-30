# 0017. Compact the directory logs of an image

- Status: Accepted
- Date: 2026-12-30
- Source: Recorded (https://github.com/xila-project/platforms/issues/938)
- Crates: image
- Review trigger: LittleFS changes the storage of its directories, or an image must be built without the driver of Core

## Context

LittleFS stores each directory as a log of commits in a pair of blocks. A mount and each path search read the complete logs on their way. LittleFS writes a log again without its old commits only when the block is full. The creation of a file by the image library adds several commits. A new image thus starts with logs that are about 1.8 times longer than necessary. A device reads them at each start. Most logs never become full on a device, because their directories do not change.

## Decision

The image library calls `little_fs::FileSystem::compact` after it copied the last file. The function calls `lfs_fs_gc` with a threshold that each log exceeds. LittleFS then writes the current entries of each directory to the second block of its pair. The library does this for both layouts. The verification runs after the compaction.

## Impact on the design priorities

- RAM: no change on the device.
- Flash memory: no change of the image size. The firmware does not call the function, so the linker removes it.
- CPU time: on the image of the WT32-SC01 Plus, the sum of the logs decreases from 25,904 to 14,704 bytes. A start with the start record of platforms#938 needs 19,468 read calls in place of 25,184 (mean of 500 starts).
- Security and stability: the entries, the attributes, the inodes and the file contents stay equal. LittleFS uses the same operation when a log is full. The rest of the new block is erased, so the first change on the device adds to the log.
- Maintainability: one call here and one function in Core.

## Alternatives that were rejected

- The default threshold of `lfs_fs_gc`, or the smallest threshold that LittleFS accepts at a mount (half a block): rejected. No log of the image reaches the first one, and only one log of 75 reaches the second one.
- Another order of the writes: rejected. Each entry needs at least one commit for its creation and one for its contents.
- A second copy of the image: rejected. It makes the same commits again.
- Attribute changes until each log is full: rejected. It needs a loop for each directory, and the library cannot see when LittleFS compacted the log.
- Direct calls to the C library from this repository: rejected. The library would need its own configuration and device callbacks, which Core has.

## Consequences

The second block of each pair keeps the old log until the next compaction. A compressed image is thus about 2 KB larger. LittleFS splits a directory when its entries need more than half a block. With 512-byte blocks, the image can thus use some more blocks (6 of 30,720 in the measured image).

## References

- `crates/image/src/lib.rs` (`format_populate_and_verify`).
- Records 0003 and 0006.
