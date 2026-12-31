# xila-tools-image

Build and verify Xila file system images: LittleFS on a Xila MBR partition or on a raw flash partition

The engine selects the owner and the permissions of each entry, and ignores those of the source. In `/applications/bundles/<package>/executables/`, a file is executable only if the manifest of the package has a target that does not start with `wasm32-`. The installer of the device has the same rule.

## Design decisions

- [0001. Keep one xila command line with engines in library crates](../../documentation/decisions/0001-one-command-line-with-library-engines.md)
- [0002. Embed the package command line and keep image data in Platforms](../../documentation/decisions/0002-embed-package-cli-and-platforms-owned-data.md)
- [0003. Build reproducible MBR disk images on 512-byte blocks](../../documentation/decisions/0003-reproducible-mbr-images.md)
- [0004. Pin cross-repository dependencies by branch and lockfile](../../documentation/decisions/0004-branch-main-dependencies-with-lockfile.md)
- [0005. Release through the workspace version tag](../../documentation/decisions/0005-workspace-release-tag.md)
- [0006. Build raw LittleFS images with a chosen block size for flash partitions](../../documentation/decisions/0006-raw-littlefs-images.md)
- [0007. Expose the host block device driver as a library crate](../../documentation/decisions/0007-host-block-device-library.md)
- [0008. Add the files of a directory to a seeded image](../../documentation/decisions/0008-overlay-directory-on-seeded-image.md)
