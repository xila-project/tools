use alloc::{borrow::ToOwned, format, string::String, vec, vec::Vec};
use core::{ops::RangeInclusive, time::Duration};

use console::{Answer, EntryKind};
use package_manifest::{
    Origin, RegistryEntry, decode_registry_entry, registry::valid_key_identifier,
};
use sha2::{Digest, Sha256};
use time_zone::TimeZone;

use crate::{
    Application, Error, Procedure, Report,
    applications::{application, run_package, run_recovery},
    procedure::{Requests, is_file_name, is_not_found, unexpected},
};

/// Files of the present installation. Only `root` can write in the parent directory, so
/// another user cannot replace them.
const DIRECTORY: &str = "/data/system/installation";
const ARCHIVE: &str = "/data/system/installation/archive.xpk";
/// Name of a file that the device did not receive completely. The request `Remove`
/// refuses it.
const PARTIAL: &str = ".transfer";
pub(crate) const SHELL: &str = "command_line_shell";
const SHELL_SILENCE: Duration = Duration::from_secs(30);
/// Longest time without output of an installation. The device checks the complete archive
/// and writes nothing then.
const INSTALLATION_SILENCE: Duration = Duration::from_secs(600);

/// The device has four digits for the year. A clock that lost its time is before 2026.
const TIMES: RangeInclusive<i64> = 1_767_225_600..=253_402_300_799;

/// The files and the choices for [`install`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Installation {
    /// The archive of the package.
    pub archive: Vec<u8>,
    /// The paths and the contents of the files of the registry that the device needs, each
    /// with its signature: `root.json`, `index.json`, the entry of the archive, and the
    /// rotations and the earlier roots when they are necessary. A path has the layout of
    /// the registry, for example `packages/dev/xila/clock/1.0.0.json`.
    /// [`install`] sends only the files that can be necessary for the archive.
    pub registry_files: Vec<(String, Vec<u8>)>,
    /// The repository on the device. Necessary for a new application when the device has
    /// more than one. An update uses the repository of the application.
    pub repository: Option<String>,
    /// Seconds since 1970 in UTC. The device uses this time to find expired files.
    pub time: i64,
    /// The person accepted the services of the package.
    pub allow_services: bool,
}

/// The present part of [`install`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Read the record of the application, set the clock and make the directories.
    Prepare,
    /// Send the files. `sent` has the bytes of the files before the present one. Add the
    /// bytes of `console::Event::Progress`.
    Send { sent: u64, total: u64 },
    /// The device checks the signatures and installs the archive. It gives no progress.
    Install,
    /// Read the record again and remove the files.
    Finish,
}

/// An application after [`install`].
#[derive(Clone, Debug, PartialEq)]
pub struct Installed {
    pub application: Application,
    pub report: Report,
}

/// Install an application, or update it when the device has it.
///
/// The device checks the signatures, the archive and the version. When the device has
/// this archive from the repository, the procedure sends nothing and only ends an
/// interrupted operation. The caller can thus start again after a lost connection.
///
/// [`Procedure::step`] gives the present part.
pub fn install(mut installation: Installation) -> Procedure<Installed> {
    Procedure::new(async move |requests| {
        requests.set_step(Step::Prepare);
        if let Some(name) = &installation.repository
            && !valid_key_identifier(name)
        {
            return Err(Error::InvalidRepository(name.clone()));
        }
        if !TIMES.contains(&installation.time) {
            return Err(Error::InvalidTime);
        }
        let entry = select_files(&mut installation)?;
        let present = application(&requests, &entry.name).await?;
        let is_complete = match &present {
            Some(present) => has(origin(present, installation.repository.as_deref())?, &entry),
            None => false,
        };
        let result = if is_complete {
            let result = run_recovery(&requests).await;
            check(&requests, &entry, result).await
        } else {
            let arguments = arguments(&installation, present.is_some());
            match send(&requests, installation).await {
                Ok(()) => {
                    requests.set_step(Step::Install);
                    let result = run_package(&requests, arguments, INSTALLATION_SILENCE).await;
                    requests.set_step(Step::Finish);
                    check(&requests, &entry, result).await
                }
                Err(error) => Err(error),
            }
        };
        requests.set_step(Step::Finish);
        // The files do no harm, and the next installation removes them.
        let _ = clear(&requests).await;
        result
    })
}

/// Find the entry of the archive, and keep only the files that the device can need for it.
fn select_files(installation: &mut Installation) -> Result<RegistryEntry, Error> {
    let digest = Sha256::digest(&installation.archive)
        .iter()
        .fold(String::new(), |text, byte| format!("{text}{byte:02x}"));
    let files = &mut installation.registry_files;
    let mut entries = files
        .iter()
        .filter_map(|(_, content)| decode_registry_entry(content).ok())
        .filter(|entry| entry.archive.sha256 == digest);
    let entry = entries.next().ok_or(Error::NoEntry)?;
    if entries.any(|other| other.name != entry.name) {
        return Err(Error::SeveralEntries);
    }

    let directory = entry.name.replace('.', "/");
    let package = format!("packages/{directory}/{}.json", entry.version);
    let rotations = format!("rotations/{directory}");
    files.retain(|(path, _)| {
        let path = path.strip_suffix(".sig").unwrap_or(path);
        ["root.json", "index.json", &package].contains(&path)
            || path.rsplit_once('/').is_some_and(|(directory, name)| {
                ["roots", &rotations].contains(&directory) && is_file_name(name)
            })
    });
    Ok(entry)
}

/// The origin of the installed application, when the device can update it from a
/// repository. The other cases stop here, before the copy of the files.
fn origin<'a>(present: &'a Application, repository: Option<&str>) -> Result<&'a Origin, Error> {
    let origin = present.origin.as_ref().ok_or(Error::UnknownOrigin)?;
    match (&origin.repository, repository) {
        (None, _) => Err(Error::LocalOrigin),
        (Some(present), Some(repository)) if present != repository => {
            Err(Error::OtherRepository(present.clone()))
        }
        _ => Ok(origin),
    }
}

/// Whether the record of the application is the one of this archive.
fn has(origin: &Origin, entry: &RegistryEntry) -> bool {
    origin.archive_sha256 == entry.archive.sha256
}

fn arguments(installation: &Installation, is_present: bool) -> Vec<String> {
    let command = if is_present { "upgrade" } else { "install" };
    let mut arguments = vec![command, ARCHIVE, "--registry-files", DIRECTORY];
    if let Some(repository) = &installation.repository {
        arguments.extend(["--repository", repository]);
    }
    if installation.allow_services {
        arguments.push("--allow-services");
    }
    arguments.into_iter().map(String::from).collect()
}

/// Set the clock and copy the files to an empty directory.
async fn send(requests: &Requests, installation: Installation) -> Result<(), Error> {
    let time = TimeZone::utc().from_utc(installation.time).date_time;
    shell(
        requests,
        format!(
            "date --set {:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
            time.year, time.month, time.day, time.hour, time.minute, time.second
        ),
    )
    .await?;

    let mut files: Vec<_> = installation
        .registry_files
        .into_iter()
        .map(|(path, content)| (format!("{DIRECTORY}/{path}"), content))
        .collect();
    files.push((ARCHIVE.into(), installation.archive));

    clear(requests).await?;
    // Each directory comes after its parent.
    let mut directories = Vec::new();
    for (path, _) in &files {
        for (end, _) in path.match_indices('/') {
            let directory = &path[..end];
            if directory.starts_with(DIRECTORY) && !directories.contains(&directory) {
                directories.push(directory);
            }
        }
    }
    for directory in directories {
        shell(requests, format!("mkdir {directory}")).await?;
    }

    let total = files.iter().map(|(_, content)| content.len() as u64).sum();
    let mut sent = 0;
    for (path, content) in files {
        requests.set_step(Step::Send { sent, total });
        sent += content.len() as u64;
        requests.write(path, move || content, None).await?;
    }
    Ok(())
}

/// Compare the record of the application with the archive. The status of `package` is not
/// sufficient: it can put the application in place and then fail to start its services.
async fn check(
    requests: &Requests,
    entry: &RegistryEntry,
    result: Result<Report, Error>,
) -> Result<Installed, Error> {
    let application = application(requests, &entry.name).await;
    let is_installed = matches!(
        &application,
        Ok(Some(Application { origin: Some(origin), .. })) if has(origin, entry)
    );
    match (result, application) {
        (Ok(report), Ok(Some(application))) if is_installed => Ok(Installed {
            application,
            report,
        }),
        (Ok(_), Ok(_)) => Err(Error::OtherArchive),
        (Ok(_), Err(Error::Session(error))) => Err(Error::NoResult(error)),
        (Err(Error::Package { report, .. }), _) if is_installed => Err(Error::Incomplete(report)),
        (Err(error), _) | (_, Err(error)) => Err(error),
    }
}

/// Remove [`DIRECTORY`], also the content of an interrupted installation.
pub(crate) async fn clear(requests: &Requests) -> Result<(), Error> {
    let mut directories = vec![DIRECTORY.to_owned()];
    let mut next = 0;
    while let Some(directory) = directories.get(next).cloned() {
        let entries = requests.list(directory.clone()).await?;
        if entries.is_none() && next == 0 {
            return Ok(());
        }
        next += 1;
        for entry in entries.unwrap_or_default() {
            let path = format!("{directory}/{}", entry.name);
            if !is_file_name(&entry.name) {
                return Err(Error::InvalidEntry(path));
            }
            if entry.statistics.kind == EntryKind::Directory {
                directories.push(path);
            } else if let Some(path) = path.strip_suffix(PARTIAL) {
                remove_partial(requests, path).await?;
            } else {
                remove(requests, path).await?;
            }
        }
    }
    for directory in directories.into_iter().rev() {
        remove(requests, directory).await?;
    }
    Ok(())
}

/// Remove the file that an interrupted transfer to `path` left.
pub(crate) async fn remove_partial(requests: &Requests, path: &str) -> Result<(), Error> {
    let partial = format!("{path}{PARTIAL}");
    let command = format!("rm {partial}");
    match requests
        .request(move |session| session.statistics(&partial))
        .await
    {
        Ok(Answer::Statistics(_)) => shell(requests, command).await,
        Err(error) if is_not_found(&error) => Ok(()),
        answer => Err(unexpected(answer)),
    }
}

/// Remove a file or an empty directory. Another session can remove it first.
async fn remove(requests: &Requests, path: String) -> Result<(), Error> {
    match requests.request(move |session| session.remove(&path)).await {
        Ok(Answer::Done) => Ok(()),
        Err(error) if is_not_found(&error) => Ok(()),
        answer => Err(unexpected(answer)),
    }
}

async fn shell(requests: &Requests, command: String) -> Result<(), Error> {
    let arguments = vec!["-c".into(), command];
    match requests.run(SHELL, arguments, SHELL_SILENCE).await? {
        (0, _) => Ok(()),
        (_, report) => Err(Error::Preparation(report)),
    }
}
