# 0001. Keep one xila command line with engines in library crates

- Status: Accepted
- Date: 2026-11-21
- Source: Recorded (https://github.com/xila-project/tools/pull/1, https://github.com/xila-project/tools/blob/main/AGENTS.md)
- Crates: all
- Review trigger: a tool cannot live in a library, or the xila package name is freed

## Context

Xila developers need host tools (disk image building, package handling, crash decoding) behind one command line. The package cannot be named `xila` in Cargo, because `xila` is the facade crate of Core. Copying tool engines into each consumer would duplicate them.

## Decision

The `xila` executable is built from the Cargo package `xila-tools` in `crates/command_line`. Each tool keeps its engine in a library crate under `crates/` (`xila-tools-image`, `xila-tools-host-block-device`, `xila-tools-crash`), so other repositories reuse the exact same code. The command line only parses arguments and calls the libraries. Libraries never parse arguments and never print. They return values and errors. Arguments are parsed with `getargs-derive` at the same exact pin (`=0.1.0`) as package_manager's `xila-package` command line, so both command lines behave identically.

## Impact on the design priorities

- RAM: host tools only. No device impact.
- Flash memory: no device impact.
- CPU time: no impact.
- Security and stability: one command-line behavior for keys and paths across the Xila tools.
- Maintainability: Platforms depends on the image library instead of carrying its own copy. A fix lands once.

## Alternatives that were rejected

- Naming the package `xila`: impossible. That name is Core's facade crate.
- One binary per tool: rejected. One command line with subcommands is easier to discover and install.
- Engines inside the executable: rejected. Consumers could not reuse them as libraries.

## Consequences

The public application programming interface (API) of each library crate (for example `build`, `Geometry`, `FileDrive`) stays stable, because Platforms depends on it.

## References

- `AGENTS.md` sections "Project Overview" and "Crates".
- `crates/command_line`.
- https://github.com/xila-project/tools/pull/1.
