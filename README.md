# Xila tools

[Documentation](https://www.xila.dev/docs/) ·
[Try Xila](https://platforms.xila.dev/) ·
[Community](https://matrix.to/#/#xila:anneraud.fr)

[![CI](https://github.com/xila-project/tools/actions/workflows/ci.yml/badge.svg)](https://github.com/xila-project/tools/actions/workflows/ci.yml) [![Rust coverage](https://codecov.io/gh/xila-project/tools/graph/badge.svg)](https://codecov.io/gh/xila-project/tools)
<!-- Vulnerabilities badge: to be added by the repository owner once the Nanobom project exists. -->

Developer tools for [Xila](https://www.xila.dev/), behind one command line: the
`xila` executable (Cargo package `xila-tools`; it cannot be named `xila`,
which is Core's facade crate).

## Install

Install from source:

```sh
cargo install --locked --git https://github.com/xila-project/tools xila-tools
```

## Usage

```sh
xila --help
xila image build --help
xila package --help
xila firmware --help
xila device --help
```

### File system images

`xila image build` creates a raw disk with the Xila MBR signature, a Xila
partition and LittleFS on 512-byte blocks. It exclusively creates its output,
remounts it, and verifies the imported contents and metadata. Existing output
files are never replaced, and an incomplete output is removed on failure.

`--layout raw` builds LittleFS on the whole image instead, with no MBR, to be
written straight to a flash partition that the firmware mounts with LittleFS.
LittleFS records the block size and block count in its superblock and refuses
any other geometry, so the image size must be the partition size and
`--block-size` the flash erase size (4096 by default for raw images; a power
of two from 512 to 65536). A raw image starts erased (every byte `0xFF`) and
uses the firmware's LittleFS options (cache 256, block cycles 500).

```sh
# Empty disk (16 MiB by default).
xila image build empty.img
# Import a directory; host ownership and timestamps are deliberately ignored.
xila image build populated.img 16777216 --root ./root
# Seed a profile from verified application bundle directories (dev.xila.clock/, ...).
xila image build native.img 16777216 \
  --profile profiles/native.txt \
  --bundles-directory bundles \
  --shortcuts profiles/native-shortcuts.txt \
  --shortcuts-directory shortcuts \
  --repositories-directory repositories
# The same profile, plus the files of a directory (your own package, for example).
xila image build custom.img 16777216 \
  --profile profiles/native.txt \
  --bundles-directory bundles \
  --root ./additions
# LittleFS for a flash partition of 3312 blocks of 4096 bytes, without an MBR.
xila image build storage.img 13565952 --layout raw --block-size 4096 --root ./root
```

A profile is data, kept by its owner (Platforms keeps its profiles in
`tools/fs_image`):

| Option | Content |
| --- | --- |
| `--profile <FILE>` | Guest applications, one per line; `pixel_painter` is seeded from the bundle `dev.xila.pixel-painter` into `/applications/bundles/`. The file stem names the profile. |
| `--bundles-directory <DIRECTORY>` | Verified bundle directories named by package identifier, each with `.xila/manifest.json`. |
| `--shortcuts <FILE>` | Native applications whose shortcuts are seeded, one per line. |
| `--shortcuts-directory <DIRECTORY>` | `<name>.json` for each listed shortcut, written to `/configuration/shared/applications/shortcuts/`. |
| `--repositories-directory <DIRECTORY>` | `*.json` package repositories, written to `/configuration/system/packages/repositories/`. |
| `--root <DIRECTORY>` | Optional directory whose entries are added to the seeded image; it maps to `/`. Directories merge. A file that the profile already has is refused: the build fails and creates no image. Added entries get the same ownership and modes as seeded ones. |

Sizes must be multiples of the block size. MBR images must accommodate the MBR
and LittleFS (at least 1049600 bytes; populated images need more); raw images
must hold at least two blocks. Images hold at most 2^32 - 1 blocks
(2199023255040 bytes for MBR images). Import accepts regular files and directories with
UTF-8 names, rejecting symbolic links and special files, even if the source
tree changes during generation. It uses sorted traversal, zero timestamps, root
ownership, directory mode 0755, executable and library mode 0555, other file
mode 0644; account directories and global application data and configuration
are 0700. Repeating a build with identical inputs and tool
versions produces identical bytes. Host-side population requires Linux or
macOS.

### Packages

`xila package` is the `xila-package` command line of
[`package_manager`](https://github.com/xila-project/package_manager), embedded
from its library. Run `xila package build .` from a Cargo, Make or CMake
project with package metadata. `xila package registry root` writes a
`root.json` of format 3. Add each launcher descriptor under
`shortcuts/` and list its path in the build metadata. The builder includes
each descriptor in the signed file inventory.

```sh
xila package bundle init ./weather example.community.weather 1.0.0 wasm32-wasip1 --xila-version 0.1 \
  --entrypoint executables/weather.wasm --display-name Weather
xila package bundle build ./weather ./Weather.app
xila package bundle archive ./Weather.app ./Weather.xpk
```

### Firmware updates

`xila firmware` creates, signs, verifies and inspects firmware update files
(`.xfu`). It is the `firmware` command of
[`package_manager`](https://github.com/xila-project/package_manager), embedded
from its library, so `xila package firmware` runs the same code. The commands
do not use the network, so the firmware signing key can stay offline.

`--partition-table` takes the binary partition table of the board, as
`nanoflash layout write` creates it. The update file holds its SHA-256, and
`verify` refuses an update for another partition table. `--signing-key` takes
the path of an Ed25519 seed file from `xila package key generate`. The root
lists its public key when `xila package registry root` gets
`--firmware-keys <DIRECTORY>`. The commands do not replace an existing file.

```sh
xila firmware create application.bin unsigned.xfu \
  --board wt32-sc01-plus --partition-table partition-table.bin \
  --xila-version 0.1.3 --security-version 1
xila firmware sign unsigned.xfu signed.xfu --signing-key firmware.seed
xila firmware inspect signed.xfu
xila firmware verify signed.xfu \
  --root root.json --root-public-key root.pub --minimum-root-version 1 \
  --board wt32-sc01-plus --partition-table partition-table.bin \
  --minimum-security-version 1 --slot-size 6291456 --output verified.bin
```

Build `xila-tools` without the default `firmware_update` Cargo feature to omit
these commands.

### Running devices

Use Xila firmware that has the console management of protocol version 5.
Disconnect your terminal from the board first. The board must be at its login
prompt or at an empty shell prompt.

At the login prompt, identify the board and sign in with an account of the board:

```sh
xila device --port "$PORT" identify
xila device --port "$PORT" create-first-account alice
xila device --port "$PORT" --user alice enable
xila device --port "$PORT" --user alice list /temporary
```

`identify` needs no account. It shows the board, the firmware and the state of the
session. The storage format is a number that identifies the formats of the firmware. It
says nothing about the content of the storage. Without this line, the number is unknown:
do not take the storage as compatible with another firmware. The size and the free space
of the storage show only after a sign-in, and only when the firmware has the
`volume_statistics` Cargo feature. The user of the session also shows only after a
sign-in: a member of the group `sudo` who signs in with `--user` has a session of
`root`. `create-first-account` works only when the board has no account. Its account is
a member of the group `sudo`. The command refuses a password that a board cannot read
at its login prompt. `enable` allows management sessions, and needs a member of the
group `sudo`. The setting persists across restarts.

With `--user`, the command asks for the password and does not show it.
`--password-file` reads the password from the first line of a file. Without a
terminal, this option is necessary. The command shows a warning when other users of
the computer can read the file. The board gives the same answer for each refusal,
also when there were too many attempts. Wait before you try again. A user name and a
password that are too long for one frame of a serial line give an error before the
command sends them.

When a person is logged in on the console of the board, omit `--user`. The command
then starts `transfer serve` at the shell prompt and uses the rights of this person.
The shell shows one error before that, because it does not know the first frame.
Without management sessions, each command stops at this point, also `identify` and
`enable`. Run `sudo transfer enable` once on the board to allow management sessions,
and `sudo transfer disable` to turn them off.

Set `PORT` to the serial port or the pseudo terminal path. Put port options
before the subcommand. Use `--baud-rate` to override 115200 bits per second
or `--pseudo-terminal` to allow full frames on a pseudo terminal.

```sh
xila device --port "$PORT" push ./example.txt /temporary/example.txt
xila device --port "$PORT" push-directory ./example /temporary/example
xila device --port "$PORT" pull /temporary/example.txt ./copy.txt
xila device --port "$PORT" list /temporary
xila device --port "$PORT" metadata /temporary/example.txt
xila device --port "$PORT" remove /temporary/example.txt
xila device --port "$PORT" run package -- list
```

Manage the applications of the board. A change needs a session with all rights:

```sh
xila device --port "$PORT" --user alice applications
xila device --port "$PORT" --user alice install-application clock.xpk --registry-files ./registry
xila device --port "$PORT" --user alice remove-application dev.xila.clock
xila device --port "$PORT" --user alice recover-applications
```

`applications` shows one line for each application: the name of the package, the
version, the repository and the SHA-256 of the archive. `remove-application` keeps the
data of the users. `recover-applications` ends an operation that a loss of power
interrupted. Each other change does this first. These two commands run `package` on the
board, so the firmware must have it. When the connection ends during a change, the change
can be complete, partial or not started: use `applications`, then
`recover-applications`.

`install-application` installs an archive, or updates the application. The board needs no
network, and checks the archive as in an installation from the registry. `./registry` has
the files of the registry for this archive with their paths there, each with its
signature: `root.json`, `index.json` and `packages/<name with / for each dot>/<version>.json`.
Some updates also need files of `rotations` and `roots`: see
[Local registry files](https://github.com/xila-project/applications/blob/main/executables/package/README.md#local-registry-files).
`./registry` can also be a copy of the complete registry: the command sends only the files
that can be necessary. The command replaces the time of the board with the time of the
computer, because the index has an expiry date. Use `--repository NAME` for a new application when the board has
more than one repository. When the package has services, the command stops: read the text
of the board, and use `--allow-services` to accept them. An application from a local
archive or from another repository cannot be updated: the command stops before the copy.
Do not run two installations on one board at the same time, because they use the same
directory there.

Show or change the settings of the board. A change needs a session with all rights, and
the board uses it after the restart:

```sh
xila device --port "$PORT" --user alice settings
xila device --port "$PORT" --user alice settings --time-zone Europe/Paris --host-name kitchen
xila device --port "$PORT" --user alice settings --time-servers time.example.com,192.0.2.1
xila device --port "$PORT" --user alice wifi "Home network"
xila device --port "$PORT" --user alice restart
```

`wifi` asks for the password of the network, or reads the first line of
`--network-password-file FILE`. Use `--open` for a network without a password. The board
checks the network only after the restart, and `settings` does not show it. Only the
Wi-Fi driver of the Espressif boards uses this network.

`restart` ends without an error when the board did not refuse the request, also when the
connection stops first. Open a session again to check it. Some boards make their USB port
in the firmware, and this port goes away. The command accepts this on Linux. macOS and
Windows were not checked.

`push` gives a new device file the read, write and execute bits of the local
file. An existing device file keeps its bits, so a pulled program stays
executable when you push it back. Use `--mode` to set other bits, also on an
existing file. `push` never sends the set-user-identifier, set-group-identifier
or sticky bit:

```sh
xila device --port "$PORT" push --mode 755 ./program /temporary/program
```

Without `--mode`, `push` first asks the device whether the destination is a
file. Another program on the device can create or remove that file before the
write starts. Windows files have no permission bits: there, the device uses 644
for a new file. `pull` creates a local file that only its owner can read and
write (600).

`push-directory` copies the content of a local directory in one session. It
creates each missing directory of DESTINATION and below it with `mkdir` in the
shell of the device, so the device needs
`/applications/executables/command_line_shell`. The parent of DESTINATION must
exist. The command replaces files that exist, and does not remove other files.
The names of the directories can contain only ASCII letters, digits, `.`, `_`
and `-`. The command refuses a symbolic link. After an error or Control+C, the
files of the complete uploads stay on the device.

Use absolute device paths. For `run`, a name in `/applications/executables`
also works. The commands of the shell, for example `cat`, are not executables.
`run` prints the output and the error output of the program, and reports a
nonzero exit status as an error. The log of the board and other
console text go to standard error. The input of the program is empty. Use
`--timeout` to change the host's 10-second idle timeout.
Each frame of the output restarts this timeout, also a frame that arrives with an
error. Other console text does not. A program that prints nothing for longer than the
timeout ends the command with an error. When a frame of the output is damaged or lost,
the command ends with an error after the program. After a sign-in, the board ends the
session after 10 seconds without a valid request. At a shell prompt, it does so after
60 seconds.

Control+C discards a partial download and sends an interrupt to the console.
During a transfer, the responder discards its staging file and returns to
the shell. A second Control+C cannot stop a blocked serial write flush. If a
device stops reading, end the `xila` process.

`xila` keeps DTR and RTS asserted while the port is open. The USB consoles
send output only while DTR is asserted. An ESP32 board resets when RTS is
asserted and DTR is not. On Linux and macOS, the kernel asserts both lines
when the port opens. It releases both lines when the port closes, if HUPCL
is set. HUPCL is set by default. On Windows, `xila` asserts DTR before RTS
and releases RTS before DTR. Reset behaviour depends on the board and its
serial driver.

The session user's file permissions apply. Uploads, removal and execution
also require root or the `sudo` group. Both transfers verify SHA-256 before
publishing the destination. Downloads do not overwrite local files.
Progress goes to standard error. Use shorter paths or arguments when a
serial request is too large.

Build `xila-tools` without the default `device_transfer` Cargo feature to omit
these commands.

### Crash reports

Use the ELF file from the exact firmware or native build that produced the
report. The decoder checks the build identifier before it resolves addresses.
Use `--allow-mismatch` with `--elf` to proceed when the identifier is missing or
different.

```sh
xila crash decode report.xcr --elf firmware.elf
xila crash decode report.xcr --elf-directory ./firmware-builds --json
xila crash decode - --elf firmware.elf < report.base64
```

The report can be binary or Base64. Use `--unwind-stack` to use the saved
stack window and ELF `.debug_frame` rules when the report already has frames.

## Workspace

| Crate | Responsibility |
| --- | --- |
| `xila-tools-image` (`crates/image`) | Image engine library: profiles, staging, image geometry (MBR or raw, block size), a host file-backed drive and memory manager, LittleFS population and verification |
| `xila-tools-host-block-device` (`crates/host_block_device`) | Host file-backed block device driver, also used by Platforms for its std file drive |
| `xila-tools-console` (`crates/console`) | Host sessions and file transfer over the Xila console protocol |
| `xila-tools-browser` (`crates/browser`) | WebAssembly module of the host sessions and the management for a web page |
| `xila-tools-management` (`crates/management`) | Manage the applications and the settings of a device over a host session |
| `xila-tools-crash` (`crates/crash`) | Verify and symbolize XCR1 crash reports with a matching ELF file |
| `xila-tools` (`crates/command_line`) | The `xila` executable: argument parsing only, calling the libraries |

## Place in the Xila dependency graph

`A ← B` means B depends on A.

```text
core, package_manager ← tools ← platforms
```

`tools` depends on Core and `package_manager` only, never on Platforms or
Applications. Platforms depends on the `xila-tools-image` and
`xila-tools-host-block-device` libraries through Git (`branch = "main"`), so
its `Cargo.lock` pins `tools` and unifies Core with the firmware: an image is
always built by the Core revision of the firmware that mounts it. Platforms
keeps its profiles, shortcuts and repositories and a thin image builder that
passes them to the library. `FileDrive` stays re-exported from
`xila-tools-image` for existing callers.

## Development

```sh
mise run format:check
mise run clippy
mise run test
mise run coverage
```

Building Core's LittleFS bindings needs libclang (`mise run ci:packages` with
`MISE_ENV=ci` installs it on Debian and Ubuntu).

## Releases

Tools ships with Core and Platforms under a shared `vX.Y.Z` tag. The
[workspace](https://github.com/xila-project/workspace) selects the revisions
for each Xila release. The `xila-tools` crate is planned for crates.io once its
dependencies can be resolved there.

## License

Licensed under the [Apache License, Version 2.0](LICENSE).

<!-- xila:footer:start -->

---

Part of **[Xila](https://www.xila.dev/)** ·
[Repositories](https://github.com/xila-project) ·
[Community](https://matrix.to/#/#xila:anneraud.fr)

Special thanks to [Martin Legand](https://www.behance.net/martinlegand) for generously designing the Xila logo.

<!-- xila:footer:end -->
