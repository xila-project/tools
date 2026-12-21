# 0002. Embed the package command line and keep image data in Platforms

- Status: Accepted
- Date: 2026-11-21
- Source: Recorded (https://github.com/xila-project/tools/pull/1, https://github.com/xila-project/package_manager/pull/59, https://github.com/xila-project/tools/blob/main/AGENTS.md)
- Crates: command_line, image
- Review trigger: package_manager stops exposing the command line as a library

## Context

Packaging, signing, verification, manifest and registry logic belongs to package_manager. The seed image content (profiles, shortcuts, repositories) belongs to Platforms. Tools sits between them and must not become a second owner of either.

## Decision

`xila package ...` embeds package_manager's `xila-package` command line, exposed as a library (package_manager record 0012). No packaging code is copied into Tools. The image library receives profiles, shortcuts, repositories and other image data as paths or values. Platforms keeps its profiles in `tools/fs_image` and passes them to `xila image build`. A tool sometimes needs a host implementation of a Core contract, for example a file-backed drive or a memory manager. It writes a small one here or uses Core's. Tools may depend on Core and package_manager only. It must never depend on Platforms or Applications. Platforms consumes Tools, so such a dependency would create a cycle. The overall dependency direction of the Xila repositories is recorded in the workspace repository.

## Impact on the design priorities

- RAM: no device impact.
- Flash memory: no device impact.
- CPU time: no impact.
- Security and stability: one owner for signing and registry rules removes contradictory implementations.
- Maintainability: a missing feature is exposed in package_manager first, then used here.

## Alternatives that were rejected

- Copying the packaging command line into Tools: rejected. It would fork the signing and registry logic.
- Embedding the default profiles and shortcuts in the image library: rejected. The data has an owner (Platforms). The library stays data-agnostic and reproducible.

## Consequences

New package features land in package_manager and appear in `xila package` at the next relock. Image content changes stay in Platforms.

One exception: Tools does not enable the `firmware-update` Cargo feature of the builder, so `xila package` has no `firmware` commands. Tools names the other default features of the builder in `Cargo.toml`. Add each new one there.

## References

- `AGENTS.md` section "Dependency direction".
- https://github.com/xila-project/tools/pull/1.
- https://github.com/xila-project/package_manager/pull/59.
