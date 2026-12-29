use alloc::{string::String, vec, vec::Vec};
use core::{fmt, time::Duration};

use console::{Answer, FailureCode, Password, Session};
use miniserde::json::{self, Number, Object, Value};

use crate::{
    Error, Procedure,
    installation::{SHELL, remove_partial},
    procedure::{Requests, unexpected},
};

const WIFI: &str = "/configuration/system/wifi.json";
/// The services refuse a file that another user can write.
const SETTINGS_MODE: u16 = 0o644;
/// The driver refuses a file that another user can read.
const WIFI_MODE: u16 = 0o600;
/// The longest profile has less than 400 bytes.
const WIFI_CAPACITY: usize = 512;
const RESTART_SILENCE: Duration = Duration::from_secs(10);

/// Settings of a device that are not secret.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Settings {
    pub time_zone: Option<TimeZone>,
    /// 1 to 3 names or addresses, each with at most 253 bytes.
    pub time_servers: Option<Vec<String>>,
    /// Name of the device on the local network, without `.local`: at most 63 ASCII letters,
    /// digits and `-`, with a letter or a digit at each end.
    pub host_name: Option<String>,
}

/// A time zone. Its rule applies, and the name is only for a person.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TimeZone {
    /// For example `Europe/Paris`.
    pub name: Option<String>,
    /// In the format of the POSIX variable `TZ`, for example `CET-1CEST,M3.5.0,M10.5.0/3`.
    pub rule: String,
}

impl TimeZone {
    /// The time zone with this name of the IANA database, also a legacy name.
    pub fn from_name(name: &str) -> Option<Self> {
        Some(Self {
            name: Some(name.into()),
            rule: time_zone::iana::time_zone_string(name)?.into(),
        })
    }
}

/// A Wi-Fi network.
pub struct Wifi {
    /// 1 to 32 bytes.
    pub name: String,
    /// The WPA2 password: 8 to 63 printable ASCII characters, or 64 hexadecimal digits.
    /// [`None`] is a network without a password.
    pub password: Option<Password>,
}

/// A value that a rule can refuse.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Setting {
    TimeZone,
    TimeServers,
    HostName,
    WifiName,
    WifiPassword,
}

impl fmt::Display for Setting {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::TimeZone => "The time zone is not valid.",
            Self::TimeServers => {
                "The device accepts 1 to 3 time servers. Each one is a name or an address with at most 253 characters."
            }
            Self::HostName => {
                "A host name has 1 to 63 letters, digits and `-`, with a letter or a digit at each end."
            }
            Self::WifiName => "The name of a Wi-Fi network has 1 to 32 bytes and no line break.",
            Self::WifiPassword => {
                "A Wi-Fi password has 8 to 63 printable ASCII characters, or 64 hexadecimal digits."
            }
        })
    }
}

/// Read the settings. A value is [`None`] when its file does not exist or is not valid. The
/// device then uses its default, and has no host name service when that file is not valid.
pub fn settings() -> Procedure<Settings> {
    Procedure::new(async |requests| {
        let file = read(&requests, &TIME_ZONE).await?;
        let time_zone = file.get("time_zone").and_then(text).map(|rule| TimeZone {
            name: file
                .get("name")
                .and_then(text)
                .filter(|name| is_zone_name(name)),
            rule,
        });
        let time_servers = match read(&requests, &TIME_SERVERS).await?.get("servers") {
            Some(Value::Array(servers)) => servers.iter().map(text).collect(),
            _ => None,
        };
        let file = read(&requests, &HOST_NAME).await?;
        Ok(Settings {
            time_zone: time_zone.filter(is_time_zone),
            time_servers: time_servers.filter(|servers: &Vec<_>| are_time_servers(servers)),
            host_name: file
                .get("host_name")
                .and_then(text)
                .filter(|name| is_host_name(name)),
        })
    })
}

/// Change the settings that are not [`None`]. The result is false when the device already
/// has them. In both cases the device uses them after [`restart`], because an earlier
/// change can still wait for it.
///
/// After an error, a part of the settings can have changed. A second call writes only the
/// ones that are different.
pub fn change_settings(changes: Settings) -> Procedure<bool> {
    Procedure::new(async move |requests| {
        let mut files = Vec::new();
        if let Some(zone) = changes.time_zone {
            check(is_time_zone(&zone), &TIME_ZONE)?;
            let rule = Some(Value::String(zone.rule));
            let name = zone.name.map(Value::String);
            files.push((&TIME_ZONE, vec![("time_zone", rule), ("name", name)]));
        }
        if let Some(servers) = changes.time_servers {
            check(are_time_servers(&servers), &TIME_SERVERS)?;
            let servers = servers.into_iter().map(Value::String).collect();
            files.push((
                &TIME_SERVERS,
                vec![("servers", Some(Value::Array(servers)))],
            ));
        }
        if let Some(name) = changes.host_name {
            check(is_host_name(&name), &HOST_NAME)?;
            files.push((&HOST_NAME, vec![("host_name", Some(Value::String(name)))]));
        }
        let mut is_changed = false;
        for (file, fields) in files {
            is_changed |= change(&requests, file, fields).await?;
        }
        Ok(is_changed)
    })
}

/// Save the Wi-Fi network that the device uses after [`restart`]. It replaces the earlier
/// one. No function reads the network, because its file has the password.
pub fn set_wifi(wifi: Wifi) -> Procedure<()> {
    Procedure::new(async move |requests| {
        if let Some(setting) = wifi.problem() {
            return Err(Error::InvalidSetting(setting));
        }
        let content = move || wifi.encode();
        store(&requests, WIFI, content, WIFI_MODE).await
    })
}

/// Restart the device. This ends the session: open it again.
///
/// The device can stop before it confirms the start. The result is then [`Ok`] too, also
/// when the device did not get the request. Only a new session shows that it is ready.
pub fn restart() -> Procedure<()> {
    Procedure::new(async |requests| {
        let arguments = vec!["-c".into(), "reboot".into()];
        match requests.run(SHELL, arguments, RESTART_SILENCE).await {
            Ok((0, _)) => {
                // The device can start again before the session finds the lost connection.
                let interrupt = |session: &mut Session| {
                    session.interrupt();
                    Ok(())
                };
                let _ = requests.request(interrupt).await;
                Ok(())
            }
            // The device can stop before it sends the exit status.
            Err(Error::NoResult(_)) => Ok(()),
            Ok((_, report)) => Err(Error::NotRestarted(report)),
            Err(error) => Err(error),
        }
    })
}

/// The JSON file of a setting. The rules are the ones of the services of the device: a
/// service that refuses its file only writes a line to the log.
struct File {
    setting: Setting,
    path: &'static str,
    /// The service refuses a larger file.
    maximum_size: usize,
    /// The other field that the service reads, and its type. The service refuses the
    /// complete file when this type is different.
    other: (&'static str, fn(&Value) -> bool),
}

const TIME_ZONE: File = File {
    setting: Setting::TimeZone,
    path: "/configuration/system/time_zone.json",
    maximum_size: 256,
    other: ("name", |name| {
        matches!(name, Value::Null | Value::String(_))
    }),
};

const TIME_SERVERS: File = File {
    setting: Setting::TimeServers,
    path: "/configuration/system/sntp.json",
    maximum_size: 1024,
    other: ("resync_interval_seconds", |seconds| {
        matches!(seconds, Value::Null | Value::Number(Number::U64(_)))
    }),
};

const HOST_NAME: File = File {
    setting: Setting::HostName,
    path: "/configuration/system/multicast_dns.json",
    maximum_size: 512,
    other: ("enabled", |enabled| {
        matches!(enabled, Value::Null | Value::Bool(_))
    }),
};

fn is_time_zone(zone: &TimeZone) -> bool {
    zone.rule.len() <= 64
        && time_zone::TimeZone::parse(&zone.rule).is_ok()
        && zone.name.as_deref().is_none_or(is_zone_name)
}

fn is_zone_name(name: &str) -> bool {
    has_only(name, 64, b"/_-+")
}

fn are_time_servers(servers: &[String]) -> bool {
    (1..=3).contains(&servers.len()) && servers.iter().all(|name| has_only(name, 253, b".-:_"))
}

fn is_host_name(name: &str) -> bool {
    has_only(name, 63, b"-") && !name.starts_with('-') && !name.ends_with('-')
}

/// Whether `text` has 1 to `maximum` ASCII letters, digits and `others`.
fn has_only(text: &str, maximum: usize, others: &[u8]) -> bool {
    (1..=maximum).contains(&text.len())
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || others.contains(&byte))
}

fn check(is_valid: bool, file: &File) -> Result<(), Error> {
    if is_valid {
        Ok(())
    } else {
        Err(Error::InvalidSetting(file.setting))
    }
}

fn text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        _ => None,
    }
}

/// The fields of a file. There are none when the device cannot read the file or its service
/// refuses it.
async fn read(requests: &Requests, file: &'static File) -> Result<Object, Error> {
    let content = match requests.request(|session| session.read(file.path)).await {
        Ok(Answer::Content(content)) => content,
        Err(console::Error::Refused {
            code: FailureCode::NotFound | FailureCode::Failed | FailureCode::InvalidRequest,
            ..
        }) => Vec::new(),
        answer => return Err(unexpected(answer)),
    };
    let (other, has_type) = file.other;
    Ok(core::str::from_utf8(&content)
        .ok()
        .and_then(|text| json::from_str(text).ok())
        .filter(|fields: &Object| fields.get(other).is_none_or(has_type))
        .unwrap_or_default())
}

/// Write the fields when the device has other ones. [`None`] removes a field. The other
/// fields of the file stay.
async fn change(
    requests: &Requests,
    file: &'static File,
    changes: Vec<(&str, Option<Value>)>,
) -> Result<bool, Error> {
    let mut fields = read(requests, file).await?;
    let present = json::to_string(&fields);
    for (name, value) in changes {
        match value {
            Some(value) => fields.insert(name.into(), value),
            None => fields.remove(name),
        };
    }
    let content = json::to_string(&fields).into_bytes();
    if content == present.as_bytes() {
        return Ok(false);
    }
    check(content.len() <= file.maximum_size, file)?;
    store(requests, file.path, move || content, SETTINGS_MODE).await?;
    Ok(true)
}

/// Write the file of a setting, also after an interrupted write.
async fn store(
    requests: &Requests,
    path: &'static str,
    content: impl FnOnce() -> Vec<u8> + 'static,
    mode: u16,
) -> Result<(), Error> {
    remove_partial(requests, path).await?;
    requests.write(path.into(), content, Some(mode)).await
}

impl Wifi {
    fn problem(&self) -> Option<Setting> {
        if !(1..=32).contains(&self.name.len()) || self.name.contains(['\0', '\r', '\n']) {
            return Some(Setting::WifiName);
        }
        let password = self.password.as_ref()?.as_str().as_bytes();
        let is_valid = match password.len() {
            8..=63 => password.iter().all(|byte| (b' '..=b'~').contains(byte)),
            64 => password.iter().all(u8::is_ascii_hexdigit),
            _ => false,
        };
        (!is_valid).then_some(Setting::WifiPassword)
    }

    /// The file of the network. The session overwrites this memory after the request, so
    /// the text must not move to a larger allocation.
    pub(crate) fn encode(&self) -> Vec<u8> {
        let mut content = Vec::with_capacity(WIFI_CAPACITY);
        let password = self.password.as_ref().map_or("", Password::as_str);
        let authentication = match self.password {
            Some(_) => "wpa2_personal",
            None => "open",
        };
        content.extend_from_slice(br#"{"version":1,"ssid":"#);
        content.extend(json::to_string(&self.name).into_bytes());
        content.extend_from_slice(br#","authentication":""#);
        content.extend_from_slice(authentication.as_bytes());
        content.extend_from_slice(br#"","credential":""#);
        // A password has no other character that JSON escapes.
        for byte in password.bytes() {
            if matches!(byte, b'"' | b'\\') {
                content.push(b'\\');
            }
            content.push(byte);
        }
        content.extend_from_slice(br#""}"#);
        content
    }
}
