use alloc::{string::String, vec, vec::Vec};
use core::{fmt, time::Duration};

use console::{Answer, FailureCode, Password};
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
        Ok(Settings {
            time_zone: read(&requests).await?.1,
            time_servers: read(&requests).await?.1,
            host_name: read(&requests).await?.1,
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
        check(changes.time_zone.as_ref())?;
        check(changes.time_servers.as_ref())?;
        check(changes.host_name.as_ref())?;
        // Each file changes, also after another one changed.
        Ok(change(&requests, changes.time_zone).await?
            | change(&requests, changes.time_servers).await?
            | change(&requests, changes.host_name).await?)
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

/// Restart the device. The session is over then: open it again.
///
/// The device can stop before it confirms the start. The result is then [`Ok`] too, also
/// when the device did not get the request. Only a new session shows that it is ready.
pub fn restart() -> Procedure<()> {
    Procedure::new(async |requests| {
        let arguments = vec!["-c".into(), "reboot".into()];
        match requests.run(SHELL, arguments, RESTART_SILENCE).await {
            // The device can stop before it sends the exit status.
            Ok((0, _)) | Err(Error::NoResult(_)) => Ok(()),
            Ok((_, report)) => Err(Error::NotRestarted(report)),
            Err(error) => Err(error),
        }
    })
}

/// A setting in a JSON file. The rules are the ones of the services of the device: a
/// service that refuses its file only writes a line to the log.
trait Record: PartialEq + Sized {
    const PATH: &'static str;
    /// The service refuses a larger file.
    const MAXIMUM_SIZE: usize;
    const SETTING: Setting;
    /// The other field that the service reads, and its type. The service refuses the
    /// complete file when this type is different.
    const OTHER: (&'static str, fn(&Value) -> bool);

    fn read(file: &Object) -> Option<Self>;
    fn is_valid(&self) -> bool;
    fn write(self, file: &mut Object);
}

impl Record for TimeZone {
    const PATH: &'static str = "/configuration/system/time_zone.json";
    const MAXIMUM_SIZE: usize = 256;
    const SETTING: Setting = Setting::TimeZone;
    const OTHER: (&str, fn(&Value) -> bool) = ("name", |name| {
        matches!(name, Value::Null | Value::String(_))
    });

    fn read(file: &Object) -> Option<Self> {
        Some(Self {
            name: string(file, "name").filter(|name| is_zone_name(name)),
            rule: string(file, "time_zone")?,
        })
    }

    fn is_valid(&self) -> bool {
        self.rule.len() <= 64
            && time_zone::TimeZone::parse(&self.rule).is_ok()
            && self.name.as_deref().is_none_or(is_zone_name)
    }

    fn write(self, file: &mut Object) {
        file.insert("time_zone".into(), Value::String(self.rule));
        match self.name {
            Some(name) => file.insert("name".into(), Value::String(name)),
            None => file.remove("name"),
        };
    }
}

fn is_zone_name(name: &str) -> bool {
    has_only(name, 64, b"/_-+")
}

/// The time servers.
impl Record for Vec<String> {
    const PATH: &'static str = "/configuration/system/sntp.json";
    const MAXIMUM_SIZE: usize = 1024;
    const SETTING: Setting = Setting::TimeServers;
    const OTHER: (&str, fn(&Value) -> bool) = ("resync_interval_seconds", |seconds| {
        matches!(seconds, Value::Null | Value::Number(Number::U64(_)))
    });

    fn read(file: &Object) -> Option<Self> {
        let Value::Array(servers) = file.get("servers")? else {
            return None;
        };
        let name = |server: &Value| match server {
            Value::String(name) => Some(name.clone()),
            _ => None,
        };
        servers.iter().map(name).collect()
    }

    fn is_valid(&self) -> bool {
        (1..=3).contains(&self.len()) && self.iter().all(|server| has_only(server, 253, b".-:_"))
    }

    fn write(self, file: &mut Object) {
        let servers = self.into_iter().map(Value::String).collect();
        file.insert("servers".into(), Value::Array(servers));
    }
}

/// The host name.
impl Record for String {
    const PATH: &'static str = "/configuration/system/multicast_dns.json";
    const MAXIMUM_SIZE: usize = 512;
    const SETTING: Setting = Setting::HostName;
    const OTHER: (&str, fn(&Value) -> bool) = ("enabled", |enabled| {
        matches!(enabled, Value::Null | Value::Bool(_))
    });

    fn read(file: &Object) -> Option<Self> {
        string(file, "host_name")
    }

    fn is_valid(&self) -> bool {
        has_only(self, 63, b"-") && !self.starts_with('-') && !self.ends_with('-')
    }

    fn write(self, file: &mut Object) {
        file.insert("host_name".into(), Value::String(self));
    }
}

/// Whether `text` has 1 to `maximum` ASCII letters, digits and `others`.
fn has_only(text: &str, maximum: usize, others: &[u8]) -> bool {
    (1..=maximum).contains(&text.len())
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || others.contains(&byte))
}

fn check<T: Record>(value: Option<&T>) -> Result<(), Error> {
    if value.is_none_or(T::is_valid) {
        Ok(())
    } else {
        Err(Error::InvalidSetting(T::SETTING))
    }
}

fn string(file: &Object, name: &str) -> Option<String> {
    match file.get(name)? {
        Value::String(text) => Some(text.clone()),
        _ => None,
    }
}

/// The fields of a file and its value. There are no fields when the device cannot read the
/// file or its service refuses it.
async fn read<T: Record>(requests: &Requests) -> Result<(Object, Option<T>), Error> {
    let content = match requests.request(|session| session.read(T::PATH)).await {
        Ok(Answer::Content(content)) => content,
        Err(console::Error::Refused {
            code: FailureCode::NotFound | FailureCode::Failed | FailureCode::InvalidRequest,
            ..
        }) => Vec::new(),
        answer => return Err(unexpected(answer)),
    };
    let (other, has_type) = T::OTHER;
    let file = core::str::from_utf8(&content)
        .ok()
        .and_then(|text| json::from_str(text).ok())
        .filter(|file: &Object| file.get(other).is_none_or(has_type))
        .unwrap_or_default();
    let value = T::read(&file).filter(T::is_valid);
    Ok((file, value))
}

/// Write `value` when the device has another one. The other fields of the file stay.
async fn change<T: Record>(requests: &Requests, value: Option<T>) -> Result<bool, Error> {
    let Some(value) = value else {
        return Ok(false);
    };
    let (mut file, present) = read(requests).await?;
    if present.as_ref() == Some(&value) {
        return Ok(false);
    }
    value.write(&mut file);
    let content = json::to_string(&file).into_bytes();
    if content.len() > T::MAXIMUM_SIZE {
        return Err(Error::InvalidSetting(T::SETTING));
    }
    store(requests, T::PATH, move || content, SETTINGS_MODE).await?;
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
