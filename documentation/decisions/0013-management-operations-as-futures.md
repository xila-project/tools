# 0013. Write each management operation as one future without an executor

- Date: 2026-12-29
- Status: Accepted
- Source: Recorded (https://github.com/xila-project/core/issues/1671)
- Crates: `xila-tools-management`, `xila-tools`
- Review trigger: an operation needs two requests at the same time, or the device gets one request for a complete operation

## Context

The list of the applications needs one request for the directory and two for each record.
An installation needs about ten requests, and its clean-up must also run after an error.
`Session` of `xila-tools-console` does one request at a time and does not wait (decision
record 0011). `xila device` waits for each answer. A web page cannot wait, because its
loop must continue.

## Decision

`xila-tools-management` has one function for each operation. The function returns a
`Procedure`: an `async` block and the present request. The block reads from top to
bottom, and starts a request on the session with `request(...).await`.

There is no executor. `Procedure::start` and `Procedure::answer` poll the block one time
for each request, with a waker that does nothing. The block can only wait for the answer
to its request, so a poll is necessary only when the caller gives this answer.

The caller keeps the session and its loop. It gives the session to each call, so the
procedure does not share it.

The crate reads the installed applications from their records with the decoder of
`package_manager`. It changes them only with the command `package` of the device. The
device thus does each check, and the crate has no second implementation. The reason of
an error is the exit status of `package`, and never its text.

## Consequences

- `xila device` and a web page can use the same sequence.
- A new operation is one `async` block. A caller needs no change for a new request in it.
- A procedure that is dropped starts no more requests. It cannot clean up then.
- The firmware needs the command `package`. Without it, the change gives
  `NotSupported`.
- A record with another format, or one that the device cannot read, shows only the name
  of its application. It does not hide the other applications.
- When the session ends during a change, the result is unknown. This has its own error,
  because a refusal means that the device changed nothing.

## Impact on the design priorities

- RAM, flash memory and CPU time of the device: no change.
- Security and stability: the device decides on each change. A name must be a valid
  package name before it goes into a path or an argument.
- Maintainability: about 110 lines for the procedure, and no state for each step.

## Rejected alternatives

- Only functions for the paths, the arguments and the records. The sequence and its
  clean-up would exist two times, in Rust and in TypeScript.
- A state machine for each operation, as in `Session`. An installation has about ten
  states, and the clean-up is a second path through them.
- An asynchronous runtime. `xila device` and the module for a web page would both need
  one, and it brings nothing: only one request runs.
- A new request of the protocol for each operation. It needs flash memory in each board,
  and `package` can already do the operations.
