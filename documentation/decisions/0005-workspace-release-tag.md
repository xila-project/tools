# 0005. Release through the workspace version tag

- Status: Accepted
- Date: 2026-11-22
- Source: Recorded (https://github.com/xila-project/tools/pull/4, https://github.com/xila-project/tools/blob/main/AGENTS.md)
- Crates: all
- Review trigger: Xila 1.0 changes the versioning policy, or crates.io publication happens

## Context

Tools was first released with its own release-plz workflow and its own tag (`xila-tools-vX.Y.Z`). Core and Platforms share one operating-system version, so a separate Tools version invites confusion about which Tools works with which firmware.

## Decision

Tools shares the Xila operating-system version with Core and Platforms. The standalone release-plz workflow and tag are retired. The workspace release tags the pinned Tools commit as `vX.Y.Z`. Before 1.0, a breaking change bumps the minor version and a compatible change bumps the patch. Version bumps go through review. The `xila-tools` Cargo package is intended for crates.io once its dependency chain supports publishing. Until then installation is `cargo install --locked --git https://github.com/xila-project/tools xila-tools`. Git dependencies stay on `main` and builds use `--locked` (record 0004). The release policy itself is recorded in the core repository (issue #276) and the workspace.

## Impact on the design priorities

- RAM: no impact.
- Flash memory: no impact.
- CPU time: no impact.
- Security and stability: one version number for the whole system removes mismatched tool/firmware pairs.
- Maintainability: one release flow for the workspace instead of one per repository.

## Alternatives that were rejected

- A standalone Tools release with its own tag: rejected. It decouples the tool version from the firmware it serves.
- Publishing to crates.io now: rejected until the dependency chain (Core's LittleFS bindings) supports publishing.

## Consequences

The workspace pins the Tools commit that each `vX.Y.Z` release ships.

## References

- `AGENTS.md` section "Releases".
- https://github.com/xila-project/tools/pull/4.
- https://github.com/xila-project/core/issues/276.
