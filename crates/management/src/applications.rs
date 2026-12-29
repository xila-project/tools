use alloc::{format, string::String, vec, vec::Vec};
use core::time::Duration;

use console::{Answer, FailureCode};
use package_manifest::{Origin, decode_origin, valid_identifier};

use crate::{
    Error, Problem, Procedure, Report,
    installation::clear,
    procedure::{Requests, is_not_found, unexpected},
};

/// One file for each installed package, with its name and `.json`.
const RECORDS: &str = "/configuration/system/packages/installed";
/// A record has at most one package key of about 4 KB, and some short texts.
const MAXIMUM_RECORD: u64 = 8 * 1024;
const PACKAGE: &str = "package";
/// Longest time without output of `package`. It writes nothing while it removes the
/// files of a large package.
const SILENCE: Duration = Duration::from_secs(120);

/// An installed application.
#[derive(Clone, Debug, PartialEq)]
pub struct Application {
    /// Name of the package, for example `dev.xila.clock`.
    pub name: String,
    /// Version, repository and digest of the archive. [`None`] when the device cannot read
    /// the record, or when the record is damaged or has a format that this crate does not
    /// know. [`remove`] works for it too.
    pub origin: Option<Origin>,
}

/// List the installed applications, in the order of their names.
pub fn applications() -> Procedure<Vec<Application>> {
    Procedure::new(async |requests| {
        // No application was installed since the first start when the directory is missing.
        let entries = requests.list(RECORDS.into()).await?.unwrap_or_default();
        let mut applications = Vec::new();
        for entry in entries {
            // A write in progress has another name.
            let Some(name) = entry
                .name
                .strip_suffix(".json")
                .filter(|name| valid_identifier(name))
            else {
                continue;
            };
            let application = if entry.statistics.size > MAXIMUM_RECORD {
                Some(Application {
                    name: name.into(),
                    origin: None,
                })
            } else {
                // Another session can remove the application.
                application(&requests, name).await?
            };
            if let Some(application) = application {
                let index = applications
                    .partition_point(|other: &Application| other.name <= application.name);
                applications.insert(index, application);
            }
        }
        Ok(applications)
    })
}

/// The installed application `name`, or [`None`]. `name` must be a valid package name.
pub(crate) async fn application(
    requests: &Requests,
    name: &str,
) -> Result<Option<Application>, Error> {
    let path = format!("{RECORDS}/{name}.json");
    let origin = match requests.request(move |session| session.read(&path)).await {
        Ok(Answer::Content(content)) => decode_origin(&content)
            .ok()
            .filter(|origin| origin.name == name),
        Err(error) if is_not_found(&error) => return Ok(None),
        // One damaged file must not hide the other applications.
        Err(console::Error::Refused {
            code: FailureCode::Failed | FailureCode::InvalidRequest,
            ..
        }) => None,
        answer => return Err(unexpected(answer)),
    };
    Ok(Some(Application {
        name: name.into(),
        origin,
    }))
}

/// Remove an application. The data of the users stays. The report can have a warning.
pub fn remove(name: &str) -> Procedure<Report> {
    let name = String::from(name);
    Procedure::new(async move |requests| {
        // The name could also be an option of `package`.
        if !valid_identifier(&name) {
            return Err(Error::InvalidName);
        }
        run_package(&requests, vec!["remove".into(), name], SILENCE).await
    })
}

/// End an interrupted installation, update or removal. The device also does this before
/// each other change, so this is necessary only when no change follows. The report says
/// whether the device completed the operation or returned to the state before it.
///
/// This also removes the files of an interrupted [`install`](crate::install).
pub fn recover() -> Procedure<Report> {
    Procedure::new(async |requests| {
        let result = run_recovery(&requests).await;
        // The files do no harm, and the next installation removes them.
        let _ = clear(&requests).await;
        result
    })
}

pub(crate) async fn run_recovery(requests: &Requests) -> Result<Report, Error> {
    run_package(requests, vec!["recover".into()], SILENCE).await
}

pub(crate) async fn run_package(
    requests: &Requests,
    arguments: Vec<String>,
    silence: Duration,
) -> Result<Report, Error> {
    match requests.run(PACKAGE, arguments, silence).await? {
        (0, report) => Ok(report),
        (status, report) => Err(Error::Package {
            problem: Problem::new(status),
            report,
        }),
    }
}
