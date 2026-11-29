# 0004. Pin cross-repository dependencies by branch and lockfile

- Status: Accepted
- Date: 2026-11-22
- Source: Recorded (https://github.com/xila-project/tools/blob/main/AGENTS.md, https://github.com/xila-project/tools/blob/main/Cargo.toml)
- Crates: all
- Review trigger: a repository switches to tag-based dependencies

## Context

Tools depends on Core and package_manager by Git. Platforms then depends on Tools, so the same Core crates must unify across all three repositories in one build.

## Decision

Cross-repository Cargo Git dependencies use `branch = "main"`, never `rev` or `tag`. The committed `Cargo.lock` holds the exact commit, and continuous integration (CI) builds with `--locked`. Repinning runs `cargo update -p <crate>`. All repositories use the same dependency URLs (`https://github.com/xila-project/core`, `https://github.com/xila-project/package_manager`), so Cargo unifies the crates instead of building two copies of Core.

## Impact on the design priorities

- RAM: one copy of each Core crate in the final binary instead of two.
- Flash memory: same. Duplicated crates would duplicate code.
- CPU time: no impact.
- Security and stability: `--locked` makes CI and releases use the reviewed lockfile, not whatever `main` points to at build time.
- Maintainability: one rule for every Xila repository. Repinning is one command.

## Alternatives that were rejected

- Pinning by `rev` in `Cargo.toml`: rejected. The pin would live in every consumer and drift. It hides the moving head that the lockfile records.
- Tags per release: rejected before 1.0. The workspace release flow tags the whole workspace (record 0005).

## Consequences

A breaking change in Core only affects Tools at the next explicit `cargo update`, and CI catches it there.

## References

- `AGENTS.md` section "Dependency direction".
- `Cargo.toml`, `Cargo.lock`.
