# xila-tools-console

Host session library for version 2 of the Xila console protocol.

Pass an open byte stream to `Session::accept` when the responder is running.
For an authenticated shell, `Session::start_on_console` starts the responder
first. It returns a plain-text shell error if the responder fails to start.
Configure transport timeouts before opening a session. If a Done frame is
lost, the request waits for the transport timeout.

The library currently reads file statistics and streams screenshot pixels
into a writer. Use the screenshot metadata to interpret the pixels.
Discard the output if the transfer fails or ends before it has sent the
announced byte count.
