# xila-tools-crash

Read and symbolize Xila crash reports. `decode` takes the bytes of a report and of
an ELF file, and uses no function of the host.

The Cargo feature `file_system` adds `find_elf`, which searches a directory for the
ELF file of a report. It is off by default, and the crate is then `no_std`. `xila crash`
enables it.

## Design decisions

- [0001. Keep one xila command line with engines in library crates](../../documentation/decisions/0001-one-command-line-with-library-engines.md)
- [0004. Pin cross-repository dependencies by branch and lockfile](../../documentation/decisions/0004-branch-main-dependencies-with-lockfile.md)
- [0005. Release through the workspace version tag](../../documentation/decisions/0005-workspace-release-tag.md)
