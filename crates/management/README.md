# xila-tools-management

Management of the applications and the settings of a Xila device over a session of
[`xila-tools-console`](../console/README.md). `xila device` uses this crate, and a web page
uses it through [`xila-tools-browser`](../browser/README.md).

The crate has no input, output, clock or thread, and compiles for
`wasm32-unknown-unknown`.

## Use

Each function returns a `Procedure`, a sequence of requests on one session:

| Function | Result |
| --- | --- |
| `applications` | The installed applications, with their version, repository and digest |
| `install` | Installs an archive with the files of its registry, or updates the application |
| `remove` | Removes an application. The data of the users stays. The result is the text of the device |
| `recover` | Ends an interrupted installation, update or removal. The result is the text of the device |
| `settings` | The time zone, the time servers and the host name |
| `change_settings` | Changes some of these settings |
| `set_wifi` | Saves the Wi-Fi network |
| `restart` | Restarts the device and ends the session. Open it again to check the restart |

The caller operates the session as for one request, and does these steps:

1. Call `start` with the session. It starts the first request.
2. Give the bytes of each event `Output` to `output`.
3. At the end of the request, give its answer or its error to `answer`. It starts the
   next request, or gives the result. A call after the result does nothing.

`map` converts the result, so that a caller can keep each procedure in one type.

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

## Installation

`install` needs the archive, the files of the registry for this archive, and the present
time. The caller gets the files, for example from the registry with HTTPS. The device
needs no network. The caller can give more files, for example the complete registry: the
procedure sends only those that can be necessary for the archive. The procedure does these
steps, and `Procedure::step` gives the present
one to show it to a person:

| Step | Work |
| --- | --- |
| `Prepare` | Reads the record of the application, sets the clock of the device, and makes the directories |
| `Send` | Sends the files, with the bytes that were sent and the total |
| `Install` | The device checks the signatures and installs the archive. It gives no progress |
| `Finish` | Reads the record again, compares its digest with the archive, and removes the files |

The device decides if it accepts the archive. The crate has no option that skips a check.
`Problem::ConsentNeeded` means that the package has services. The report names them. Ask
the person, then call `install` again with `allow_services`. Do not ask when
`Report::is_complete` is false, because the person cannot see each service. Try again.

After a lost connection, open the session and call `install` again. When the device has
the archive from the repository, the procedure sends nothing. It ends an interrupted
operation and removes the files.

The device cannot update an application that comes from a local archive or from another
repository, or that has a damaged record. The procedure then gives an error before it sends
a file. For a local archive and a damaged record, remove the application first.

## Settings

Each setting has its own JSON file on the device. A change keeps the fields that the crate
does not know, and writes nothing when the device has the value. It replaces the complete
file when the service of the device refuses it, for example for a field with another type.
The device replaces a file completely or not at all. Before a write, the crate removes the
file that an interrupted write left. Do not change the same setting in two sessions at the
same time.

The services of the device read their files at the start only, so call `restart` after the
last change. The crate has the rules of these services and refuses a value before the first
request, because a service that refuses its file only writes a line to the log.

`TimeZone::from_name` finds the rule of a time zone. Its table has about 14 KB in a
WebAssembly module, or 7 KB compressed.

No function reads the Wi-Fi network, because its file has the password. The crate and the
session overwrite the memory of the password after its use.

## Errors

`Error::Package` has the reason of the command `package` of the device. The crate reads
only its exit status. The text of the command is for a person: show it as text, and never
as markup. It can have control characters.

The session can find after a pause that its status does not permit the operation. The
error is then `console::Error::NotPermitted`, and the device got no request.

`Error::NoResult` is the end of the session during a change. The change can be complete,
partial or not started. Read `applications` again, and use `recover`.

An exit status is not a proof, because each program can write a false frame to the
console. Read `applications` again after a change.

## Limits

- An application has no displayed name and no size, because its record does not have them.
- `package` has a time limit without output: 600 seconds for an installation, and 120
  seconds for a removal and a recovery.
- `install` replaces the time of the device with the time of the caller, also when the
  device has a better time. It refuses a time before 2026.
- Two sessions use the same directory on the device. Do not start two installations at the
  same time: one can remove the files of the other. The device refuses a damaged archive.
- `Error::NotStored` does not tell a full storage from another storage error. An older firmware
  gives the same failure code for both.
- The storage must hold the archive and the application at the same time.
- After a consent for services, `install` sends all files again.
- On a serial line, the request with a repository name of more than about 45 characters
  does not fit in a frame.
- When the connection is lost, the files stay in `/data/system/installation`. The next
  `install` or `recover` removes them.
- `change_settings` does not remove a setting, and does not start a host name service that
  the device has off.
- `set_wifi` accepts a network without a password or with WPA2. The device tries the
  network after the restart, so an incorrect password gives no error. Only the Wi-Fi
  driver of the Espressif boards uses the network.
- `Application::origin` is `None` when the device cannot read the record, when the record
  is larger than 8 KiB, or when it has another format, for example on a newer device.

## License

Licensed under the [Apache License, Version 2.0](../../LICENSE).
