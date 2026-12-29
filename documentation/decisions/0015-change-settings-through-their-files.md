# 0015. Change the settings of a device through their files

- Date: 2026-12-29
- Status: Accepted
- Source: Recorded (https://github.com/xila-project/core/issues/1671)
- Crates: `xila-tools-management`, `xila-tools`
- Review trigger: the device gets one interface for its settings, or a service reads its file again after a change

## Context

A person who prepares a new board sets its time zone, its time servers, its host name and
its Wi-Fi network. Each service of the device reads its own JSON file in
`/configuration/system` at the start. The device has no command for the time servers and
the host name. The commands for the time zone and Wi-Fi are for a person at the shell:
`wifi connect` reads the password from a terminal.

## Decision

The crate reads and writes the files with the requests `Read` and `Write`. It reads a file
before a change and keeps the fields that it does not know. It gives the mode of each file:
644, and 600 for the Wi-Fi network, because the services refuse other modes.

A service that refuses its file only writes a line to the log. The crate thus has the same
rules as the services, and refuses a value before the first request. It reads a file with
the same types as the service. When the service refuses the file, the crate gives no value,
and a change replaces the complete file.

A reset during a write leaves a file with the suffix `.transfer`, and the device then
refuses the next write. The crate removes this file before each write.

No function reads the Wi-Fi network. `Password` of `xila-tools-console` gives its text to
the crate, which writes it directly to the buffer of the file. This buffer has its final
size from the start, so no copy stays in the memory.

The time zone table of `xila-time-zone` gives the rule for a name, also for the earlier
names that a web browser can give.

## Consequences

- The firmware does not change.
- The rules exist in Core, Platforms and this crate. A change of a file format needs a
  change here.
- The device uses a change only after a restart. One restart is sufficient for all changes.
- The person sees an incorrect Wi-Fi password only after the restart.

## Impact on the design priorities

- RAM, flash memory and CPU time of the device: no change.
- Security and stability: a write replaces a complete file. The password is not in a text
  of an error, an argument or a log.
- Maintainability: three settings share one trait with their path, size and rules. The
  time zone table adds 14,337 bytes to a WebAssembly module, 7,043 bytes compressed.

## Rejected alternatives

- Commands of the shell. Two of the four settings have no command, and a password in an
  argument is visible to other programs.
- The configuration readers of Core as a dependency. They are private, or need the virtual
  file system, which does not belong in a web page.
- A connection test of the Wi-Fi network before the restart. `wifi connect` needs a
  terminal, and a program that `Run` starts has no input.
