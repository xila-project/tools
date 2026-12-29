# 0016. Give a web page one function for all management operations

- Date: 2026-12-29
- Status: Accepted
- Source: Recorded (https://github.com/xila-project/core/issues/1671)
- Crates: `xila-tools-browser`, `xila-tools-management`
- Review trigger: the module has more than 150 KB with gzip, or a page needs an operation while another one runs

## Context

The board manager needs the operations of `xila-tools-management`: applications,
settings, the Wi-Fi network and a restart. Each operation is a `Procedure` with its own
type of result (decision record 0013). The module of decision record 0012 has one method
for each request of the session.

## Decision

The module has one method `manage`. Its argument is an object with the member `request`
and the values of the operation. The result has the same member. TypeScript checks both
with a union type.

`Procedure::map` converts each result to a JavaScript value, so the module keeps one
present procedure of one type. The module gives it the end of each request inside
`receive` and `advance`. The next request is then in the output before the page takes it,
and the loop of the page does not change.

One `completed` or `failed` ends each operation, also when the session closes. `closed`
then follows. A page thus has one place for the result of a restart, which always ends the
session.

An error has a fixed `code`, as for a request, and `report` with the text of the board.

`manage` first checks the state of the session, and then the values. It refuses a value of
another JavaScript type. A network without a password needs `null`, so that a missing
password never makes an open network.

A successful restart ends the session in `xila-tools-management`, because a board can
start again before the session finds the lost connection.

The build uses the small form of the SHA-256 function of `sha2`.

The table of the time zones is in the module.

## Consequences

- The module has about 89 KB with gzip and 192 KB without it (29 December 2026,
  `wasm-opt` 133). It had 37 KB and 83 KB before.
- A new operation needs one arm in `procedure`, its types and a test.
- The page gets no `progress` and no `output` event during an operation.
- The table of the time zones has 7 KB of the 89 KB. The settings take a rule and not only
  a name, so the table can move out of the module without a change of `manage`.

## Impact on the design priorities

- RAM, flash memory and CPU time of the device: no change.
- Security and stability: the page has the checks of `xila device`.
- Maintainability: the module has no rule and no sequence of its own.

## Rejected alternatives

- One method for each operation. Eight methods, each with the same code for its start,
  and an installation with seven arguments.
- The sequences in TypeScript. They would exist two times.
- A second module for the management. It needs its own copy of the session, because two
  modules have separate memories.
- A JSON file with the time zones that the page loads with the settings. It needs a
  program that writes the file, one more file in the release and its load in the page, and
  saves 7 KB for a person who does not open the settings.
