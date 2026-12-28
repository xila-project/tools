# 0012. Give a web page the host session as a WebAssembly module

- Date: 2026-12-28
- Status: Accepted
- Source: Recorded (https://github.com/xila-project/core/issues/1671)
- Crates: `xila-tools-browser`, `xila-tools-console`
- Review trigger: the module has more than 150 KB with gzip, or a page needs a request while another one runs

## Context

The board manager is a web page that does the operations of `xila device`. Decision
record 0011 makes `xila-tools-console` the only host implementation of the console
protocol. The page is TypeScript, so it needs a binding to this crate.

## Decision

`xila-tools-browser` compiles `xila-tools-console` to WebAssembly with `wasm-bindgen`.
It changes only the types. It has no rule of the session, no port, no timer and no
thread.

The page has the only loop. It gives the received bytes and the time of
`performance.now()`. It takes the bytes to send, the events and the time of the next
call. A time has whole microseconds in the module, so that a call at the time of
`nextDeadline` is never too early.

An event is one JavaScript object with the member `type`. An error is an `Error` with a
fixed `code`, which the page translates. The TypeScript types of the events are in
`src/types.d.ts`. `wasm-bindgen` generates the types of the class. Continuous integration
checks both with the code of a page.

A password comes in as a JavaScript string. The module copies it one time, to memory that
does not move, and overwrites the copy after the use.

`mise run build:browser` makes an archive with the module and a file with the SHA-256 of
the archive. The same sources and tools give the same archive, also in another directory.

## Consequences

- The module has about 37 KB with gzip (28 December 2026, `wasm-opt` 133).
- JavaScript cannot overwrite a string. The copy of a password in the page stays until
  the garbage collection of the browser.
- The versions of the `wasm-bindgen` crate and of its command must be the same. The build
  stops when they are different.
- `cargo test` does not run the crate, because it is empty for another target. The tests
  run the built module in Node.js.
- The file `src/types.d.ts` and the Rust code can become different. The tests compare the
  objects, and the check of the types finds an error in the file, but no tool compares the
  two.

## Impact on the design priorities

- RAM, flash memory and CPU time of the device: no change.
- Security and stability: the page has the checks of `xila device`.
- Maintainability: a new operation of the session needs one method and its types.

## Rejected alternatives

- A package of a package registry: the page pins one release of Xila and copies its
  files, and a registry adds an account and a second version number.
- `serde-wasm-bindgen` for the events: the Rust names and types would become the
  interface of the page.
- Futures for the requests: the page would still need the events for the output, the
  progress and a changed status.
