# 0009. Send the local file mode in `xila device push`

- Date: 2026-12-24
- Status: Accepted
- Source: Recorded (https://github.com/xila-project/core/issues/1132)
- Crates: `xila-tools`, `xila-tools-console`
- Review trigger: the console protocol reports the mode of a device file

## Context

A pushed program had no execute bit, so it could not run. Version 3 of the
console protocol gives `WriteBegin` an optional field with the permission bits
of the file, at most `0777`.

## Decision

A new device file gets the read, write and execute bits of the local file. An
existing device file keeps its bits. `--mode` gives other bits, in octal, to a
new or an existing file. `xila device push` never sends the
set-user-identifier, set-group-identifier or sticky bit.

The device keeps the bits of a replaced file when `WriteBegin` has no mode.
Without `--mode`, the command therefore asks for the metadata of the
destination first. It sends the bits of the local file only when the
destination is not a regular file. A Windows host has no permission bits and
sends none, unless the user gives `--mode`.

A session stops at the greeting when the versions differ. The error names the
older side. The tool supports one protocol version.

## Consequences

- A new program can run directly after `push`.
- A program stays executable after `pull` and `push`. This is important
  because `pull` creates a local file with mode `600`: the protocol does not
  report the mode of a device file.
- `push` needs one more exchange without `--mode`.
- The metadata request and the write are two exchanges. If another task creates
  the file between them, the write replaces its bits. If another task removes
  it, the new file gets the bits that the device selects.

## Impact on the design priorities

- RAM, flash memory and CPU time of the device: none in this repository.
- Security and stability: a `push` without `--mode` does not change the access
  to an existing device file.

## Rejected alternatives

- Always send the bits of the local file, as `cp -p` does: a pulled file would
  give the device file mode `600`.
- A flag in `WriteBegin` that applies the mode only to a new file: it removes
  the second exchange and the race, and it needs one more change of the
  protocol.
- A separate request that sets the mode: the file would exist with the wrong
  mode for a moment.
- Set the execute bit from the file name: implicit and surprising.
