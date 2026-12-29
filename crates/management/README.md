# xila-tools-management

Management of the applications of a Xila device over a session of
[`xila-tools-console`](../console/README.md). `xila device` uses this crate.

The crate has no input, output, clock or thread. It compiles for
`wasm32-unknown-unknown`, so a web page can use the same code.

## Use

Each function returns a `Procedure`, a sequence of requests on one session:

| Function | Result |
| --- | --- |
| `applications` | The installed applications, with their version, repository and digest |
| `remove` | Removes an application. The data of the users stays. The result is the text of the device |
| `recover` | Ends an interrupted installation, update or removal. The result is the text of the device |

The caller operates the session as for one request, and does these steps:

1. Call `start` with the session. It starts the first request.
2. Give the bytes of each event `Output` to `output`.
3. At the end of the request, give its answer or its error to `answer`. It starts the
   next request, or gives the result. A call after the result does nothing.

```rust
# use console as xila_tools_console;
use xila_tools_console::{Error, Options, Session};
use xila_tools_management::applications;

let mut session = Session::new(Options::default());
let mut procedure = applications();
// The session is not open, so the first request ends the procedure.
let result = procedure.start(&mut session);
assert_eq!(result, Some(Err(Error::Closed.into())));
```

The changes need a session with all rights. The device checks them.

## Errors

`Error::Package` has the reason of the command `package` of the device. The crate reads
only its exit status. The text of the command is for a person: show it as text, and never
as markup. It can have control characters.

`Error::NoResult` is the end of the session during a change. The change can be complete,
partial or not started. Read `applications` again, and use `recover`.

An exit status is not a proof, because each program can write a false frame to the
console. Read `applications` again after a change.

## Limits

- An application has no displayed name and no size, because its record does not have them.
- A program of `package` has a time limit of 120 seconds without output.
- `Application::origin` is `None` when the device cannot read the record, when the record
  is larger than 8 KiB, or when it has another format, for example on a newer device.

## License

Licensed under the [Apache License, Version 2.0](../../LICENSE).
