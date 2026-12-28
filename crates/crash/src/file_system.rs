use std::{
    fs,
    io::{self, Read as _, Seek as _},
    path::{Path, PathBuf},
};

use crate::{BuildIdentifier, Result, matches_identifier, parse_elf};

/// Find the ELF matching a recorded build identifier. Directory entries are
/// considered in name order so duplicate copies select the same file.
pub fn find_elf(directory: &Path, identifier: BuildIdentifier) -> Result<(PathBuf, Vec<u8>)> {
    if identifier == BuildIdentifier::None {
        return Err(
            "The report has no build identifier. Specify --elf and --allow-mismatch.".into(),
        );
    }
    let mut candidates = fs::read_dir(directory)?.collect::<io::Result<Vec<_>>>()?;
    candidates.sort_unstable_by_key(|entry| entry.file_name());
    for entry in candidates {
        if !entry.file_type()?.is_file() {
            continue;
        }
        let mut file = fs::File::open(entry.path())?;
        let mut magic = [0; 4];
        if file.read(&mut magic)? != 4 || magic != *b"\x7fELF" {
            continue;
        }
        file.rewind()?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        if let Ok(object) = parse_elf(&bytes)
            && matches_identifier(&object, &bytes, identifier)?
        {
            return Ok((entry.path(), bytes));
        }
    }
    Err("No ELF in the directory matches the crash report".into())
}
