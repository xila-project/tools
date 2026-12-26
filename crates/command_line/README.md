# xila-tools

The Xila developer command line.

The default `device_transfer` Cargo feature enables `xila device`.
See [Running devices](../../README.md#running-devices).

`xila device push` gives a new device file the permission bits of the local
file. An existing device file keeps its bits, unless `--mode` gives other bits.

`xila device push-directory` copies a directory and creates the missing
directories on the device.

The default `firmware_update` Cargo feature enables `xila firmware` and
`xila package firmware`.
See [Firmware updates](../../README.md#firmware-updates).

## Design decisions

- [0001. Keep one xila command line with engines in library crates](../../documentation/decisions/0001-one-command-line-with-library-engines.md)
- [0002. Embed the package command line and keep image data in Platforms](../../documentation/decisions/0002-embed-package-cli-and-platforms-owned-data.md)
- [0004. Pin cross-repository dependencies by branch and lockfile](../../documentation/decisions/0004-branch-main-dependencies-with-lockfile.md)
- [0005. Release through the workspace version tag](../../documentation/decisions/0005-workspace-release-tag.md)
- [0008. Add the files of a directory to a seeded image](../../documentation/decisions/0008-overlay-directory-on-seeded-image.md)
- [0009. Send the local file mode in `xila device push`](../../documentation/decisions/0009-send-the-local-file-mode-in-device-push.md)
- [0010. Create device directories with the shell](../../documentation/decisions/0010-create-device-directories-with-the-shell.md)
