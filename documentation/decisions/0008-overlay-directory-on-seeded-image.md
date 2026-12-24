# 0008. Add the files of a directory to a seeded image

- Status: Accepted
- Date: 2026-12-24
- Source: Recorded (https://github.com/xila-project/platforms/issues/555)
- Crates: image, command_line
- Review trigger: a caller needs to replace a seeded file

## Context

`xila image build` refused `--root` together with `--profile`. An image from `--root` alone has no account directories and no `/system/accounts/.seed-pending`, so the device cannot create the first account. A developer who wanted an own package on a seeded image had to create these entries by hand.

## Decision

`--root` and `--profile` can be used together. `Staging::add_directory` copies the directory into the staging directory of the profile. The usual build then writes the staging directory to the image.

Directories merge. Any other entry that exists on both sides stops the build before it creates the image.

The staging directory has mode 0700 on Unix, because the added files can be private.

## Impact on the design priorities

- RAM and flash memory: no change on a device. Only the added files enter the image.
- CPU time: the host copies the added files one more time.
- Security and stability: the copy reads through the same descriptor-relative traversal as `--root` alone, so it follows no symbolic link. No added file can change a seeded file.
- Maintainability: the image engine keeps one source directory. Ownership and modes stay a function of the path.

## Alternatives that were rejected

- A new option, such as `--overlay`: `--root` already means a host directory that maps to `/`.
- The added directory wins: it can replace a seeded bundle file or the first-account marker without a message.
- Merge the two directories while the engine writes the image: it avoids the copy, but changes each step of validation, writing and verification, and adds build functions to the public API.

## Consequences

Platforms' `tools/fs_image` can use `Staging::add_directory` after `stage`.

## References

- `crates/image/src/profile.rs`, `crates/command_line/src/lib.rs`.
