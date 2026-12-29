# xila-tools-browser

The host session of [`xila-tools-console`](../console/README.md) as a WebAssembly module
for a web page. The module has no serial port and no timer: the page gives it the received
bytes and the time, and takes the bytes to send and the events.

## Build

```sh
mise run build:browser
mise run test:browser
```

The module is in `target/browser-module`. `target/xila-tools-browser.tar.gz` has the same
files, and `target/xila-tools-browser.tar.gz.sha256` has the digest of the archive.

## Use

[`tests/page.ts`](tests/page.ts) has the complete loop of a page: a port, a timer and the
events. [`src/types.d.ts`](src/types.d.ts) describes the events, the errors and the
options.

- Wait for the default export before each other use. It loads the `.wasm` file beside the
  module. The policy of the page needs `'wasm-unsafe-eval'` in `script-src`.
- After each call, send `takeOutput()` until it is `undefined`, handle each `nextEvent()`,
  and set the timer for `nextDeadline()` again.
- Call `advance` before a request when the page did not run for some seconds. The session
  then checks first if the board still knows it.
- A text in an event comes from the board. Show it with `textContent`, never as markup.
- The bytes of `takeOutput()` can have a password. Overwrite them with `fill(0)` after the
  use.
- After a removed cable, call `interrupt()`: it ends the present request with `closed`.
  Then stop the timer and call `free()`. Do not use the session after `free()`.
- An error without `code` is an error of the module, for example a use after `free()` or
  a panic. Discard the session. After a panic, load the page again.

The rules of the sign-in and the limits are those of
[`xila-tools-console`](../console/README.md).

## Design decisions

- [0011. Give the host session no input and no output](../../documentation/decisions/0011-host-session-without-input-and-output.md)
- [0012. Give a web page the host session as a WebAssembly module](../../documentation/decisions/0012-host-session-as-webassembly-module.md)

## License

Licensed under the [Apache License, Version 2.0](../../LICENSE).
