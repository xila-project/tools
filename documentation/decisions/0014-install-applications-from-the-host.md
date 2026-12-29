# 0014. Install an application from the host with one procedure and a private directory

- Date: 2026-12-29
- Status: Accepted
- Source: Recorded (https://github.com/xila-project/core/issues/1671)
- Crates: `xila-tools-management`, `xila-tools`
- Review trigger: the console protocol gets a request that installs an archive, or `package` gives its progress

## Context

A web page and `xila device` must install an application on a board without a network. The
command `package` of the board can install a local archive with local registry files. It
checks each signature, the digest and the expiry date. The host must copy the files, start
the command and remove the files, also after an error.

## Decision

One function, `install`, does an installation and an update. It reads the record of the
application first. Without a record it runs `package install`, and with one `package
upgrade`. The name of the application comes from the registry entry with the digest of the
archive, so the caller does not give it.

When the record already has the digest of the archive and a repository, the procedure sends
nothing, runs `package recover` and removes the files. A caller that lost the connection
thus calls `install` again. A record without a repository is from a local archive, and no
signature of a registry was checked for it. The digest is then not sufficient.

`package upgrade` always refuses an application from a local archive, an application from
another repository than `--repository`, and a damaged record. The procedure reads the record
in each case, so it gives these errors itself, before the copy of the files.

The caller can give all files of a registry. The procedure sends `root.json`, `index.json`,
the entry, the earlier roots and the rotations of this package, each with its signature. The
paths of the entry and of the rotations come from the name in the entry. The removal of the
files validates the names of a listing.

A write that the device refuses with `Failed` is `NotStored`, with a text about a full
storage. The protocol has no code for a full storage yet, so this is only a hint.

The files go to `/data/system/installation`. Only `root` can write in its parent directory,
so another user cannot make this directory first or replace a file in it. The path is
fixed. Each installation first removes the directory that an interrupted one left, and
`recover` removes it too.

After `package`, the procedure compares the digest in the record with the archive. The
exit status is not sufficient. `package` can put the application in place and then fail
for a service: this is `Incomplete`.

`Procedure::step` gives the present part of the installation: `Prepare`, `Send`, `Install`
or `Finish`. `Send` has the bytes of the complete files and the total, so that a caller can
show one progress for all files. The check of the signatures is not a separate step.
`package` does it before the installation in the same command, and the host cannot see
when it ends.

The procedure sets the clock of the board to the time of the host. The expiry check of the
index needs the time, and a board without a network starts its clock at the build date. The
procedure does this also when the board has a correct time: to read the time needs one more
command, and its output is a text for a person.

## Consequences

- The board makes each decision about trust. The host has no option that skips a check.
- A person who accepts the services sends the files two times. The page can show the
  services of the archive before the first installation to prevent this.
- A lost connection leaves the files on the storage until the next installation or
  recovery.
- The storage must hold the archive and the application at the same time.

## Impact on the design priorities

- RAM and flash memory of the device: no change. The firmware already has `package` and
  the shell.
- CPU time: the shell starts one time for each directory.
- Security and stability: the paths of the files can have only letters, digits, `.`, `_`,
  `-` and `+`, because the shell reads them. The directory belongs to `root`.
- Maintainability: the sequence and its clean-up exist one time.

## Rejected alternatives

- Two functions, `install` and `update`. The caller must then know the state of the board,
  and a second attempt after a lost connection can need the other function.
- A directory in `/temporary`. Each user can write there, so the procedure must first make
  sure that the directory is its own, and set its mode.
- `--allow-untrusted` as an option. A page could then install an archive that the registry
  does not publish.
- A step for the check of the signatures. The text of `package` would be the only sign of
  it, and a program must not read this text.
