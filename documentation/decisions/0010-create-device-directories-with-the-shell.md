# 0010. Create device directories with the shell

- Date: 2026-12-25
- Status: Accepted
- Source: Recorded (https://github.com/xila-project/applications/issues/516)
- Crates: `xila-tools`
- Review trigger: the console protocol gets a new version for another reason, or a board has the transfer responder and no shell executable

## Context

`package install ARCHIVE --registry-files DIRECTORY` reads a directory with the
layout of a registry. `xila device push` copies one file into a directory that
exists. No request of the console protocol creates a directory.

## Decision

`xila device push-directory SOURCE DESTINATION` copies the content of a local
directory in one session. It asks for the metadata of each directory. For a
missing directory, it uses the present `Run` request to start
`command_line_shell -c 'mkdir PATH'`. The exit status gives the result, and the
text of the shell goes to the standard error.

One request creates one directory. A `Run` request has a small limit for its
arguments, and the status then belongs to one path.

The shell parses the path. The command accepts only ASCII letters, digits, `.`,
`_` and `-` in the names of directories. It checks this before it opens the port.

The command is general. It does not know packages or registries.

## Consequences

- A device with the transfer responder and the shell executable needs no new
  firmware.
- `mkdir` creates one level, so the parent of `DESTINATION` must exist.
- An error in the middle leaves the files that are complete. A second start
  replaces them.
- The command does not remove files that are only on the device.

## Impact on the design priorities

- RAM, flash memory and CPU time of the device: no new code.
- Security and stability: `Run` and a write have the same access rule on the
  device. No character of a path has a special meaning for the shell.

## Rejected alternatives

- A `CreateDirectory` request: it needs flash memory in each board with the
  responder, and a new version of the protocol for the device, this tool and the
  website. The responder ignores a request that it does not know, so an older
  device gives only a timeout.
- Create the parents in `WriteBegin`: it needs flash memory, and an incorrect
  destination of `push` then creates directories and gives no error.
- One command that also installs the package: `package install` needs `sudo`, and
  the user types the password on the console.
