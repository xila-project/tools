# xila-tools-console

Host session library for version 5 of the Xila console protocol. A session can
identify a device, sign in, transfer files and run programs.

`Session` has no input, output, clock or thread. It compiles for
`wasm32-unknown-unknown`, so a web page and `xila device` use the same code. See
[decision record 0011](../../documentation/decisions/0011-host-session-without-input-and-output.md).

## Use

The caller has the port and the clock. It repeats these steps:

1. Send the bytes of `Session::output` to the port, then give their number to
   `Session::written`.
2. Give the bytes from the port to `Session::receive`, with the present time.
3. Call `Session::advance` with the present time, at the latest at
   `Session::next_deadline`.
4. Take each event with `Session::next_event`.

The time is a duration from a start that the caller selects.

```rust
use std::time::Duration;
use xila_tools_console::{Options, Session};

let mut session = Session::new(Options::default());
session.open()?;
session.advance(Duration::ZERO);
// The first bytes are the frame of `Hello`.
assert!(session.output().starts_with(b"~XC"));
# Ok::<(), xila_tools_console::Error>(())
```

`open` is the first request. One request runs at a time: another one gives the
error `Busy` until the event `Completed` or `Failed` arrives. The event `Output`
has the output of the program that `run` started, and `Text` has the console text
that is not a frame, for example the log. Both come from the device, so show them
as text and never as markup.

## Sign-in

A device at its login prompt answers `open` with the state `SignInRequired`, or
`AccountRequired` when it has no account. Then use `authenticate` or
`create_first_account`. The session sends the password only directly after an
answer of the device, because the terminal of the device does not show the input
then. A `Password` is overwritten when it is dropped. `create_first_account` gives the
error `InvalidPassword` for a password that no device accepts.

The device gives one answer for each refusal of a sign-in, and does not say if the
account exists. After a refusal, the user must wait before the next attempt.

When a person is logged in on the console of the device, the shell does not know the
frame and shows its prompt again. The session then types `transfer serve` one time
after a prompt that ends with `$ `, and has the rights of this person.

## Limits

- `FrameLimit::Short` is the default. A frame then has at most 256 characters,
  which each serial bridge can transfer. A user name and a password that do not
  fit give the error `CredentialsTooLong`. `FrameLimit::Long` is for a pseudo
  terminal.
- `read` keeps the complete file in memory. `Options::maximum_size` is its limit,
  16 MiB by default. A larger file gives the error `TooLarge` before its content
  is sent. A list has the same limit for the memory of its entries.
- A request that is lost is sent again after 3 seconds. `run` is sent again only when
  its last frame is damaged. The device then sends its last answer again, and does not
  start the program a second time. After three repeats that each get a damaged frame
  within 3 seconds, the session closes with `Damaged`. Other damaged frames do not stop
  the program. One `run` is sent again ten times at most, because the device does not
  read its input during the program. After that, a correct last frame, `silence` or
  `interrupt` ends the request.
- `run` can wait without end in these cases, because no last frame arrives:
  - the device restarts during the program;
  - the last frame is lost without a trace, or the repeat of the request is lost;
  - damaged frames arrive again and again with less than 3 seconds between them;
  - the last frame loses its line feed and a long text follows. The two are then one
    line that is too long, and not a damaged frame.

  Give `silence` to `run`: the session then closes with `NoAnswer`. Without it, only
  `interrupt` ends the request.
- When another responder starts on the console during a program, the session closes with
  `NoAnswer`. It sends no Control+C, because this would stop the other responder. If the
  greeting of this responder is damaged, the session cannot recognize it: it sends `run`
  again, and the program can start a second time.
- The session overwrites the content of `write` at the end of the request. The SHA-256
  library keeps a copy of the last bytes, at most 63, in memory that is free. This can
  be a complete small file, for example one with a password of a network.
- When `advance` comes more than one second late, for example after the computer slept,
  the time limit starts again. This occurs one time until the device sends a frame.
- If the answer to `run` is lost, the session closes with `NoAnswer`, although the
  program can run. It sends Control+C first.
- A damaged or lost frame of the output of a program leaves a gap. `Exited` then has
  the value false for `is_output_complete`. The board does not send the output again.
- A program that `run` starts has a pipe for its output and no console input. Each
  program can still open the output of the console and write a false frame, for example
  a false exit status. Only a program of root can open the input of the console, and
  thus read a password. Such a program can also change the accounts directly.
- The session supports one version of the protocol. The errors `DeviceOlder` and
  `HostOlder` name the side to update.
