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

`xila device push` sends the read, write and execute bits of the local file.
`--mode` gives other bits, in octal. It does not send the set-user-identifier,
set-group-identifier or sticky bit. A Windows host has no permission bits and
sends none, unless the user gives `--mode`. The device then selects them.

A session stops at the greeting when the versions differ. The error names the
older side. The tool supports one protocol version.

## Consequences

- A new program can run directly after `push`.
- `push` also changes the bits of an existing device file, as `cp -p` does.
- `pull` creates a local file with mode `600`, because the protocol does not
  report the mode of a device file. A later `push` sends `600`, unless the user
  gives `--mode`.

## Impact on the design priorities

- RAM, flash memory and CPU time of the device: none in this repository.
- Security and stability: a local file that more users can read gives the same
  access to the device file.

## Rejected alternatives

- A separate request that sets the mode: the file would exist with the wrong
  mode for a moment.
- Set the execute bit from the file name: implicit and surprising.
