# Design decisions

This folder holds the decision records of this repository. Each record is one Markdown file named `NNNN-short-title.md`, where `NNNN` is a four-digit number in date order inside this repository. A record states one design decision, the context, the reasons, the impact on the design priorities (RAM, flash memory, CPU time, security and stability, maintainability), the rejected alternatives and the consequences. The header of a record gives its status, its date, its source, the crates or packages it concerns (`Crates:`), and the event or measurement that should make someone revisit it (`Review trigger:`). Records are written in ASD-STE100 Simplified Technical English: one idea per sentence, short active sentences, present tense, the same term for the same concept, no em or en dashes. A record has `Source: Recorded (link)` when a pull request, issue, commit or document states the decision, or `Source: Inferred` when the code and the history show a deliberate choice without a recorded decision. Never rewrite an accepted record: a change of decision is a new record that supersedes the old one, and the old one gets `Superseded by NNNN`. Read this folder before you change a design that a record covers, and add or supersede a record when you make a design choice.

| Number | Title | Status | Date |
| ------ | ----- | ------ | ---- |
| 0001 | Keep one xila command line with engines in library crates | Accepted | 2026-11-21 |
| 0002 | Embed the package command line and keep image data in Platforms | Accepted | 2026-11-21 |
| 0003 | Build reproducible MBR disk images on 512-byte blocks | Accepted | 2026-11-21 |
| 0004 | Pin cross-repository dependencies by branch and lockfile | Accepted | 2026-11-22 |
| 0005 | Release through the workspace version tag | Accepted | 2026-11-22 |
| 0006 | Build raw LittleFS images with a chosen block size for flash partitions | Accepted | 2026-11-22 |
| 0007 | Expose the host block device driver as a library crate | Accepted | 2026-11-28 |
| 0008 | Add the files of a directory to a seeded image | Accepted | 2026-12-24 |
| 0009 | Send the local file mode in `xila device push` | Accepted | 2026-12-24 |
| 0010 | Create device directories with the shell | Accepted | 2026-12-25 |
| 0011 | Give the host session no input and no output | Accepted | 2026-12-28 |
| 0012 | Give a web page the host session as a WebAssembly module | Accepted | 2026-12-28 |
| 0013 | Write each management operation as one future without an executor | Accepted | 2026-12-29 |
| 0014 | Install an application from the host with one procedure and a private directory | Accepted | 2026-12-29 |
| 0015 | Change the settings of a device through their files | Accepted | 2026-12-29 |
| 0016 | Give a web page one function for all management operations | Accepted | 2026-12-29 |
| 0017 | Compact the directory logs of an image | Accepted | 2026-12-30 |
