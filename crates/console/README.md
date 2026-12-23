# xila-tools-console

Host session library for version 2 of the Xila console protocol.

Pass an open byte stream to `Session::accept` when the responder is running.
For an authenticated shell, `Session::start_on_console` starts the responder
first. It sends a carriage return (the Enter key) and types `transfer serve`
only after a shell prompt that ends with `$ ` shows. At a login prompt, it
types nothing more and returns an error. The carriage return is one empty answer
to that prompt. It returns a plain-text shell error if the responder fails to
start.
Configure transport timeouts before opening a session. If a Done frame is
lost, the request waits for the transport timeout.

The library reads file statistics and streams screenshot pixels into a
writer. Use the screenshot metadata to interpret the pixels. Discard any
partial result if the transfer fails.

Enable the `file_transfer` Cargo feature to upload and download files, list
directories, remove entries and run executables. Use `Session::connect` when
the responder is running and opening the port can discard its greeting.
Select the serial transport to limit outgoing data chunks to 176 bytes.
Pseudo terminals can use the responder's full chunk size, up to 512 bytes.

Use `Session::start_on_console_with_transport` to start the responder with
an idle timeout and explicit transport limits. During program execution,
console output also counts as activity. Serial framing is the default.
