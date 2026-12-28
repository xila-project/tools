# 0011. Give the host session no input and no output

- Date: 2026-12-28
- Status: Accepted
- Source: Recorded (https://github.com/xila-project/core/issues/1671)
- Crates: `xila-tools-console`, `xila-tools`
- Review trigger: a device can send data without a request, or two requests must run at the same time

## Context

`xila device` and the board manager, a web page, must do the same operations on a
device. The session of protocol version 4 read from and wrote to a blocking byte
stream. A web page cannot block, and has no thread that it can stop. A second
implementation in the page would have its own errors.

Version 5 of the console protocol lets a host identify a device and sign in with
frames, without a shell prompt (Core decision record 0469).

## Decision

`xila-tools-console` is the only host implementation of the protocol. `Session` is
a state machine. The caller gives it the received bytes and the time. It takes the
bytes to send and the events. The crate has no port, file, thread, clock or
terminal, and compiles for `wasm32-unknown-unknown`. Continuous integration checks
this.

`xila device` is a small blocking loop around the session. Each operation that the
web page needs is also a command or an option of `xila device`.

The session follows the rules of Core decision record 0469 for a host. It sends
`Hello` first and gives a number to each request. It sends a lost request again,
but never `Run`. It sends a password only directly after an answer to `Hello`. If the
answer to the password is lost, it sends the same frame again after 3 seconds without
a new `Hello`. If the device restarted in this time, the frame arrives at the login
prompt. The shell discards it, but the terminal can send it back to the host.

One request runs at a time. A file is complete in memory, with a limit that the
caller sets.

A device at its login prompt answers `Hello` itself. When a person is logged in, the
shell does not know the frame and shows its prompt again. The session then types
`transfer serve` one time after a prompt that ends with `$ `, and has the rights of
this person.

The session supports one protocol version, as in decision record 0009.

## Consequences

- `xila device` works at the login prompt with `--user`, and at a shell prompt without
  it.
- At a shell prompt, the shell shows one error for the unknown `Hello` line.
- Tests of the session need no port and no real time.
- A program that prints nothing for longer than `--timeout` ends the command with
  an error, as before.
- An upload keeps the complete file in the memory of the host.
- The output of a program that `Run` starts arrives in `Data` frames, and the log as
  text. The input of the program is the null device, so it cannot read what the host
  sends. The session cannot know who wrote a frame: a program that opens the output of
  the console can give it a false state or a false exit status. Only a program of root
  can open the input of the console and read a password, and such a program can also
  change the accounts directly.

## Impact on the design priorities

- RAM, flash memory and CPU time of the device: no change.
- Security and stability: a password is overwritten after use, and no error text
  has it. The host never types a password at a prompt.
- Maintainability: one implementation for all hosts.

## Rejected alternatives

- An asynchronous interface with futures: `xila device` would need an executor, and
  the caller would still need to give the time.
- A trait for the port: a web page cannot implement a blocking `read`.
- A protocol implementation in TypeScript: two implementations of the same rules.
