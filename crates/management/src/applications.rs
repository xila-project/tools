use alloc::{
    format,
    string::{String, ToString},
    vec::Vec,
};
use core::time::Duration;

use console::{Answer, FailureCode};
use package_manifest::{Origin, decode_origin, valid_identifier};

use crate::{Error, Problem, Procedure, procedure::Requests};

/// One file for each installed package, with its name and `.json`.
const RECORDS: &str = "/configuration/system/packages/installed";
const PACKAGE: &str = "package";
/// Longest time without output of `package`. It writes nothing while it removes the
/// files of a large package.
const SILENCE: Duration = Duration::from_secs(120);

/// An installed application.
#[derive(Clone, Debug, PartialEq)]
pub struct Application {
    /// Name of the package, for example `dev.xila.clock`.
    pub name: String,
    /// Version, repository and digest of the archive. [`None`] when the record is damaged
    /// or has a format that this crate does not know. [`remove`] works for it too.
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
            let path = format!("{RECORDS}/{}", entry.name);
            let content = match requests.request(move |session| session.read(&path)).await {
                Ok(Answer::Content(content)) => content,
                // Another session removed the application.
                Err(error) if is_not_found(&error) => continue,
                answer => return Err(unexpected(answer)),
            };
            applications.push(Application {
                name: name.into(),
                origin: decode_origin(&content)
                    .ok()
                    .filter(|origin| origin.name == name),
            });
        }
        applications.sort_by(|first, second| first.name.cmp(&second.name));
        Ok(applications)
    })
}

/// Remove an application. The data of the users stays.
pub fn remove(name: &str) -> Procedure<()> {
    let name = String::from(name);
    Procedure::new(async move |requests| {
        // The name could also be an option of `package`.
        if !valid_identifier(&name) {
            return Err(Error::InvalidName);
        }
        run_package(&requests, ["remove".into(), name]).await
    })
}

/// End an interrupted installation, update or removal. The device also does this before
/// each other change, so this is necessary only when no change follows.
pub fn recover() -> Procedure<()> {
    Procedure::new(async |requests| run_package(&requests, ["recover".into()]).await)
}

async fn run_package<const COUNT: usize>(
    requests: &Requests,
    arguments: [String; COUNT],
) -> Result<(), Error> {
    let answer = requests
        .request(move |session| {
            session.run(
                PACKAGE,
                &arguments.each_ref().map(String::as_str),
                Some(SILENCE),
            )
        })
        .await;
    match answer {
        Ok(Answer::Exited { status: 0, .. }) => Ok(()),
        Ok(Answer::Exited { status, .. }) => Err(Error::Package {
            problem: Problem::new(status),
            text: String::from_utf8_lossy(&requests.take_output())
                .trim()
                .to_string(),
        }),
        Err(error) if is_not_found(&error) => Err(Error::NotSupported),
        answer => Err(unexpected(answer)),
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
