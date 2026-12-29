use console::Password;
use js_sys::{Array, Reflect, Uint8Array};
use management::{
    Application, Error, Installation, Problem, Procedure, Report, Setting, Settings, Step,
    TimeZone, Wifi,
};
use wasm_bindgen::prelude::*;

use crate::{
    event::{self, new_error, number, object},
    read_password,
};

/// The rule of a time zone, from its name in the IANA database.
#[wasm_bindgen(js_name = timeZone, unchecked_return_type = "TimeZone | undefined")]
pub fn time_zone(name: &str) -> Option<JsValue> {
    TimeZone::from_name(name).map(convert_time_zone)
}

/// The procedure of an `Operation` in `types.d.ts`. Its result is a `Result` there.
/// [`None`] when the module does not have this operation or cannot use one of its values.
pub fn procedure(operation: &JsValue) -> Option<Procedure<JsValue>> {
    let request = field(operation, "request")?;
    let text = |name| field(operation, name).map(read_text);
    // Each procedure gives the name and the value of one field.
    let procedure = match request.as_string()?.as_str() {
        "applications" => management::applications().map(|applications| {
            let list: Array = applications.into_iter().map(convert_application).collect();
            ("applications", list.into())
        }),
        "install" => management::install(read_installation(operation)?).map(|installed| {
            let fields = [
                ("application", convert_application(installed.application)),
                ("report", convert_report(&installed.report)),
            ];
            ("installed", object(&fields))
        }),
        "remove-application" => management::remove(&text("name")?).map(convert_change),
        "recover" => management::recover().map(convert_change),
        "settings" => {
            management::settings().map(|settings| ("settings", convert_settings(settings)))
        }
        "change-settings" => management::change_settings(read_settings(operation)?)
            .map(|is_changed| ("isChanged", is_changed.into())),
        "set-wifi" => management::set_wifi(Wifi {
            name: text("name")?,
            password: read_network_password(operation),
        })
        .map(|()| NOTHING),
        "restart" => management::restart().map(|()| NOTHING),
        _ => return None,
    };
    Some(procedure.map(|field| object(&[("request", request), field])))
}

/// [`object`] does not add this field.
const NOTHING: (&str, JsValue) = ("", JsValue::UNDEFINED);

/// A field that has a value.
fn field(object: &JsValue, name: &str) -> Option<JsValue> {
    let value = Reflect::get(object, &name.into()).ok()?;
    (!value.is_undefined()).then_some(value)
}

/// A value of another type becomes an empty text, which each procedure refuses.
fn read_text(value: JsValue) -> String {
    value.as_string().unwrap_or_default()
}

fn read_bytes(value: JsValue) -> Option<Vec<u8>> {
    let bytes: Uint8Array = value.dyn_into().ok()?;
    Some(bytes.to_vec())
}

/// Only `null` is a network without a password. A missing value is an incorrect password.
fn read_network_password(operation: &JsValue) -> Option<Password> {
    let password = field(operation, "password").unwrap_or_default();
    (!password.is_null()).then(|| match password.dyn_ref() {
        Some(password) => read_password(password),
        None => String::new().into(),
    })
}

/// [`None`] for a change without a value, for example of a time zone with an unknown name.
fn read_settings(operation: &JsValue) -> Option<Settings> {
    let settings = Settings {
        time_zone: field(operation, "timeZone").map(|zone| TimeZone {
            name: field(&zone, "name").map(read_text),
            rule: field(&zone, "rule").map(read_text).unwrap_or_default(),
        }),
        time_servers: field(operation, "timeServers").map(|servers| {
            let servers: Array = servers.dyn_into().unwrap_or_default();
            servers.iter().map(read_text).collect()
        }),
        host_name: field(operation, "hostName").map(read_text),
    };
    (settings != Settings::default()).then_some(settings)
}

fn read_installation(operation: &JsValue) -> Option<Installation> {
    let files: Array = field(operation, "registryFiles")?.dyn_into().ok()?;
    let time = field(operation, "time")?.as_f64()?;
    Some(Installation {
        archive: read_bytes(field(operation, "archive")?)?,
        registry_files: files
            .iter()
            .map(|file| {
                let file: Array = file.dyn_into().ok()?;
                Some((file.get(0).as_string()?, read_bytes(file.get(1))?))
            })
            .collect::<Option<_>>()?,
        repository: field(operation, "repository").map(read_text),
        time: (time / 1000.0) as i64,
        allow_services: field(operation, "allowServices") == Some(JsValue::TRUE),
    })
}

fn convert_change(report: Report) -> (&'static str, JsValue) {
    ("report", convert_report(&report))
}

fn convert_application(application: Application) -> JsValue {
    let origin = application.origin.map(|origin| {
        object(&[
            ("version", origin.version.into()),
            ("repository", origin.repository.into()),
            ("archiveDigest", origin.archive_sha256.into()),
        ])
    });
    object(&[("name", application.name.into()), ("origin", origin.into())])
}

fn convert_report(report: &Report) -> JsValue {
    object(&[
        ("text", (&*report.text).into()),
        ("isComplete", report.is_complete.into()),
    ])
}

fn convert_settings(settings: Settings) -> JsValue {
    let servers = settings.time_servers.map(|servers| {
        let list: Array = servers.into_iter().map(JsValue::from).collect();
        list
    });
    object(&[
        ("timeZone", settings.time_zone.map(convert_time_zone).into()),
        ("timeServers", servers.into()),
        ("hostName", settings.host_name.into()),
    ])
}

fn convert_time_zone(zone: TimeZone) -> JsValue {
    object(&[("name", zone.name.into()), ("rule", zone.rule.into())])
}

pub fn convert_step(step: Step) -> JsValue {
    let name = match step {
        Step::Prepare => "prepare",
        Step::Send { sent, total } => {
            return object(&[
                ("type", "step".into()),
                ("step", "send".into()),
                ("sent", number(sent)),
                ("total", number(total)),
            ]);
        }
        Step::Install => "install",
        Step::Finish => "finish",
    };
    object(&[("type", "step".into()), ("step", name.into())])
}

/// An `Error` with the member `code`, and with `report` when the board gave a text.
pub fn error(error: &Error) -> JsValue {
    let (code, report) = match error {
        Error::Session(error) => return event::error(error),
        Error::InvalidName | Error::InvalidRepository(_) => ("invalid-argument", None),
        Error::InvalidSetting(setting) => (
            match setting {
                Setting::TimeZone => "invalid-time-zone",
                Setting::TimeServers => "invalid-time-servers",
                Setting::HostName => "invalid-host-name",
                Setting::WifiName => "invalid-wifi-name",
                Setting::WifiPassword => "invalid-wifi-password",
            },
            None,
        ),
        Error::InvalidTime => ("invalid-time", None),
        Error::InvalidEntry(_) => ("unexpected-file", None),
        Error::NoEntry => ("no-entry", None),
        Error::SeveralEntries => ("several-entries", None),
        Error::UnknownOrigin => ("unknown-origin", None),
        Error::LocalOrigin => ("local-origin", None),
        Error::OtherRepository(_) => ("other-repository", None),
        Error::NoResult(_) => ("no-result", None),
        Error::NotSupported(_) => ("unsupported", None),
        Error::Package { problem, report } => (
            match problem {
                Problem::Other => "failed",
                Problem::StorageFull => "storage-full",
                Problem::Busy => "package-busy",
                Problem::Expired => "expired",
                Problem::NotTrusted => "not-trusted",
                Problem::Incompatible => "incompatible",
                Problem::ConsentNeeded => "consent-needed",
            },
            Some(report),
        ),
        Error::Preparation(report) => ("not-prepared", Some(report)),
        Error::NotStored(report) => ("not-stored", Some(report)),
        Error::Incomplete(report) => ("incomplete", Some(report)),
        Error::NotRestarted(report) => ("not-restarted", Some(report)),
        Error::OtherArchive => ("other-archive", None),
    };
    new_error(code, &error.to_string(), report.map(convert_report).into())
}
