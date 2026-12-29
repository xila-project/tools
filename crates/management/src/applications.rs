use alloc::{format, string::String, vec, vec::Vec};
use core::time::Duration;

use console::{Answer, FailureCode};
use package_manifest::{Origin, decode_origin, valid_identifier};

use crate::{Error, Problem, Procedure, Report, procedure::Requests};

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
        let entries = match requests.request(|session| session.list(RECORDS)).await {
            Ok(Answer::Entries(entries)) => entries,
            // No application was installed since the first start.
            Err(error) if is_not_found(&error) => Vec::new(),
            answer => return Err(unexpected(answer)),
        };
        let mut applications = Vec::new();
        for entry in entries {
            // The name comes from the device. A write in progress has another name.
            let Some(name) = entry
                .name
                .strip_suffix(".json")
                .filter(|name| valid_identifier(name))
            else {
                continue;
            };
            let mut origin = None;
            if entry.statistics.size <= MAXIMUM_RECORD {
                let path = format!("{RECORDS}/{}", entry.name);
                match requests.request(move |session| session.read(&path)).await {
                    Ok(Answer::Content(content)) => {
                        origin = decode_origin(&content)
                            .ok()
                            .filter(|origin| origin.name == name);
                    }
                    // Another session removed the application.
                    Err(error) if is_not_found(&error) => continue,
                    // One damaged file must not hide the other applications.
                    Err(console::Error::Refused {
                        code: FailureCode::Failed | FailureCode::InvalidRequest,
                        ..
                    }) => {}
                    answer => return Err(unexpected(answer)),
                }
            }
            applications.push(Application {
                name: name.into(),
                origin,
            });
        }
        applications.sort_by(|first, second| first.name.cmp(&second.name));
        Ok(applications)
    })
}

/// Remove an application. The data of the users stays. The report can have a warning.
pub fn remove(name: &str) -> Procedure<Report> {
    let name = String::from(name);
    Procedure::new(async move |requests| {
        // The name could also be an option of `package`.
        if !valid_identifier(&name) {
            return Err(Error::InvalidName);
        }
        run_package(&requests, vec!["remove".into(), name]).await
    })
}

/// End an interrupted installation, update or removal. The device also does this before
/// each other change, so this is necessary only when no change follows. The report says
/// whether the device completed the operation or returned to the state before it.
pub fn recover() -> Procedure<Report> {
    Procedure::new(async |requests| run_package(&requests, vec!["recover".into()]).await)
}

async fn run_package(requests: &Requests, arguments: Vec<String>) -> Result<Report, Error> {
    let answer = requests
        .request(move |session| {
            let arguments: Vec<_> = arguments.iter().map(String::as_str).collect();
            session.run(PACKAGE, &arguments, Some(SILENCE))
        })
        .await;
    match answer {
        Ok(Answer::Exited {
            status,
            is_output_complete,
        }) => {
            let report = requests.report(is_output_complete);
            match status {
                0 => Ok(report),
                _ => Err(Error::Package {
                    problem: Problem::new(status),
                    report,
                }),
            }
        }
        Err(error) if is_not_found(&error) => Err(Error::NotSupported),
        // The device did not start the command.
        Err(error @ console::Error::Refused { .. }) => Err(error.into()),
        Err(error) if !requests.is_sent() => Err(error.into()),
        answer => Err(Error::NoResult(
            answer.err().unwrap_or(console::Error::Protocol),
        )),
    }
}

fn is_not_found(error: &console::Error) -> bool {
    matches!(
        error,
        console::Error::Refused {
            code: FailureCode::NotFound,
            ..
        }
    )
}

fn unexpected(answer: Result<Answer, console::Error>) -> Error {
    answer.err().unwrap_or(console::Error::Protocol).into()
}
