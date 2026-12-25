use std::{
    fs, io,
    path::{Path, PathBuf},
};

use console::EntryKind;

use super::DeviceSession;

/// Executable that runs `mkdir`. The console protocol has no request that
/// creates a directory.
const SHELL: &str = "command_line_shell";

/// The content of a local directory, with the paths on the device.
pub(super) struct DirectoryContent {
    /// Each directory comes after its parent.
    pub(super) directories: Vec<String>,
    pub(super) files: Vec<(PathBuf, String)>,
}

impl DirectoryContent {
    pub(super) fn read(source: &Path, destination: &str) -> io::Result<Self> {
        let mut content = Self {
            directories: Vec::new(),
            files: Vec::new(),
        };
        content.add(source, destination)?;
        Ok(content)
    }

    fn add(&mut self, local: &Path, remote: &str) -> io::Result<()> {
        check_path(remote)?;
        self.directories.push(remote.into());
        let mut entries = fs::read_dir(local)?.collect::<io::Result<Vec<_>>>()?;
        entries.sort_by_key(fs::DirEntry::file_name);
        for entry in entries {
            let path = entry.path();
            let name = entry.file_name();
            let name = name
                .to_str()
                .ok_or_else(|| invalid(format!("The name of {} is not UTF-8.", path.display())))?;
            let remote = format!("{remote}/{name}");
            // This type does not follow a symbolic link.
            let kind = entry.file_type()?;
            if kind.is_dir() {
                self.add(&path, &remote)?;
            } else if kind.is_file() {
                self.files.push((path, remote));
            } else {
                return Err(invalid(format!(
                    "{} is not a regular file or a directory.",
                    path.display()
                )));
            }
        }
        Ok(())
    }
}

/// The shell of the device parses this path, so accept only characters without
/// a special meaning.
fn check_path(path: &str) -> io::Result<()> {
    let valid = path.strip_prefix('/').is_some_and(|path| {
        path.split('/').all(|name| {
            !matches!(name, "" | "." | "..")
                && name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
        })
    });
    if valid {
        Ok(())
    } else {
        Err(invalid(format!(
            "The device directory {path:?} must be an absolute path with only letters, digits, `.`, `_` and `-` in its names."
        )))
    }
}

/// Create the directory `path` on the device if nothing has this path.
pub(super) fn create(session: &mut DeviceSession, path: &str) -> io::Result<()> {
    match session.statistics(path) {
        Ok(statistics) if statistics.kind == EntryKind::Directory => return Ok(()),
        Ok(_) => {
            return Err(invalid(format!(
                "{path} exists on the device and is not a directory."
            )));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let command = format!("mkdir {path}");
    // The shell writes the reason of an error on the console.
    let status = session.run(SHELL, &["-c", &command], &mut io::stderr())?;
    if status == 0 {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "The device cannot create the directory {path}. `{command}` ended with status {status}."
        )))
    }
}

fn invalid(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}
