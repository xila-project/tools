# xila-tools-console

Host session library for version 3 of the Xila console protocol. A session with
a responder of another version fails at the greeting. The error gives both
versions and names the older side.

Pass an open byte stream to `Session::accept` when the responder is running.
For an authenticated shell, `Session::start_on_console` starts the responder
first. It sends a carriage return (the Enter key) and types `transfer serve`
only after a shell prompt that ends with `$ ` shows. At a login prompt, it
types nothing more and returns an error. The carriage return is one empty answer
to that prompt. A text line after the command, such as a log line of the
device, does not stop the start. If the shell prompt returns or no greeting
arrives, the last such line is the error. A start that fails after the command
sends the console interrupt, so that a responder does not keep the console.
Configure transport timeouts before opening a session. If a Done frame is
lost, the request waits for the transport timeout.

The library reads file statistics and streams screenshot pixels into a
writer. Use the screenshot metadata to interpret the pixels. Discard any
partial result if the transfer fails.

Enable the `file_transfer` Cargo feature to upload and download files, list
directories, remove entries and run executables. `Session::push` takes the
permission bits of the device file, at most `0o777`, or none. Without them, the
device selects them. Use `Session::connect` when
the responder is running and opening the port can discard its greeting.
Select the serial transport to limit outgoing data chunks to 176 bytes.
Pseudo terminals can use the responder's full chunk size, up to 512 bytes.

Use `Session::start_on_console_with_transport` to start the responder with
an idle timeout and explicit transport limits. During program execution,
console output also counts as activity. Serial framing is the default.

A replaced file keeps its bits when `Session::push` gets no mode. `xila device
push` therefore asks `Session::statistics` first. It sends the bits of the local
file only for a new destination, unless `--mode` gives bits. See
[decision record 0009](../../documentation/decisions/0009-send-the-local-file-mode-in-device-push.md).
