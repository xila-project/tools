use super::*;

const TIME_ZONE: &str = "/configuration/system/time_zone.json";
const TIME_SERVERS: &str = "/configuration/system/sntp.json";
const HOST_NAME: &str = "/configuration/system/multicast_dns.json";
const WIFI: &str = "/configuration/system/wifi.json";
const PARIS: &str = "CET-1CEST,M3.5.0,M10.5.0/3";

impl<T: Debug + PartialEq> Board<T> {
    #[track_caller]
    fn answer_missing(&mut self, path: &str) {
        self.expect(&format!("statistics {path}"));
        self.answer(&[failure(FailureCode::NotFound)]);
    }

    #[track_caller]
    fn expect_write(&mut self, path: &str, mode: &str, content: &str) {
        self.answer_missing(&format!("{path}.transfer"));
        let size = content.len();
        self.expect(&format!("write {path} {size} {mode}"));
        self.answer(&[Message::Done]);
        let mut written = Vec::new();
        while written.len() < size {
            self.expect("data");
            written.append(&mut self.data);
            self.answer(&[Message::Done]);
        }
        assert_eq!(String::from_utf8(written).unwrap(), content);
        self.expect("end");
        self.answer(&[Message::Done]);
    }
}

fn paris() -> TimeZone {
    TimeZone {
        name: Some("Europe/Paris".into()),
        rule: PARIS.into(),
    }
}

pub(super) fn host_name(name: &str) -> Settings {
    Settings {
        host_name: Some(name.into()),
        ..Settings::default()
    }
}

fn time_servers(names: &[&str]) -> Settings {
    Settings {
        time_servers: Some(names.iter().map(|name| (*name).into()).collect()),
        ..Settings::default()
    }
}

#[test]
fn a_time_zone_has_the_rule_of_its_name() {
    assert_eq!(TimeZone::from_name("Europe/Paris"), Some(paris()));
    // A web browser can give the earlier name.
    let kolkata = TimeZone::from_name("Asia/Calcutta").unwrap();
    assert_eq!(kolkata.rule, "IST-5:30");
    assert_eq!(TimeZone::from_name("Europe/Nowhere"), None);
}

#[test]
fn the_settings_are_the_files_of_the_device() {
    let mut board = Board::new(settings());
    board.answer_path(
        TIME_ZONE,
        &format!(r#"{{"name":"Europe/Paris","time_zone":"{PARIS}"}}"#),
    );
    board.answer_path(
        TIME_SERVERS,
        r#"{"servers":["time.example.com","192.0.2.1"],"resync_interval_seconds":600}"#,
    );
    board.answer_path(HOST_NAME, r#"{"enabled":null,"host_name":"kitchen"}"#);
    board.expect_result(Ok(Settings {
        time_zone: Some(paris()),
        time_servers: Some(vec!["time.example.com".into(), "192.0.2.1".into()]),
        host_name: Some("kitchen".into()),
    }));
}

/// The device uses its default for each of them.
#[test]
fn a_file_that_the_device_cannot_use_gives_no_value() {
    for code in [FailureCode::Failed, FailureCode::InvalidRequest] {
        let mut board = Board::new(settings());
        board.answer_missing(TIME_ZONE);
        board.expect(&format!("statistics {TIME_SERVERS}"));
        board.answer(&[failure(code)]);
        board.answer_path(HOST_NAME, "{");
        board.expect_result(Ok(Settings::default()));
    }

    for (time_zone, servers, name) in [
        (r#"{"time_zone":"Paris"}"#, r#"{"servers":[]}"#, "-a"),
        (r#"{"time_zone":1}"#, r#"{"servers":["a",1]}"#, "a.b"),
        ("[]", r#"{"servers":"a"}"#, ""),
        // The service refuses the complete file for the type of one field.
        (
            r#"{"name":1,"time_zone":"UTC0"}"#,
            r#"{"servers":["a"],"resync_interval_seconds":-1}"#,
            r#"a","enabled":"yes"#,
        ),
    ] {
        let mut board = Board::new(settings());
        board.answer_path(TIME_ZONE, time_zone);
        board.answer_path(TIME_SERVERS, servers);
        board.answer_path(HOST_NAME, &format!(r#"{{"host_name":"{name}"}}"#));
        board.expect_result(Ok(Settings::default()));
    }

    let mut board = Board::new(settings());
    board.expect(&format!("statistics {TIME_ZONE}"));
    board.answer(&[failure(FailureCode::PermissionDenied)]);
    board.expect_result(Err(refused(FailureCode::PermissionDenied)));
}

/// The device ignores such a name, and uses the rule.
#[test]
fn a_time_zone_with_an_invalid_name_has_only_its_rule() {
    for name in ["Europe Paris", "", &"a".repeat(65)] {
        let mut board = Board::new(settings());
        board.answer_path(
            TIME_ZONE,
            &format!(r#"{{"name":"{name}","time_zone":"UTC0"}}"#),
        );
        board.answer_missing(TIME_SERVERS);
        board.answer_missing(HOST_NAME);
        board.expect_result(Ok(Settings {
            time_zone: Some(TimeZone {
                name: None,
                rule: "UTC0".into(),
            }),
            ..Settings::default()
        }));
    }
}

/// A reset during a write leaves this file, and the device then refuses each new write.
#[test]
fn the_file_of_an_interrupted_write_is_removed_before_the_next_write() {
    let start = || {
        let mut board = Board::new(set_wifi(wifi("Open", None)));
        board.expect(&format!("statistics {WIFI}.transfer"));
        board
    };
    let find = |board: &mut Board<()>| {
        board.answer(&[Message::FileStatistics {
            kind: EntryKind::File,
            size: 1,
        }]);
        board.expect(&format!("run command_line_shell -c rm {WIFI}.transfer"));
    };
    let exit = |status| {
        [
            Message::Done,
            Message::Data { data: b"Text" },
            Message::Exited {
                status,
                output_size: 4,
            },
        ]
    };
    let mut board = start();
    find(&mut board);
    board.answer(&exit(0));
    assert!(board.request().starts_with(&format!("write {WIFI} ")));

    let mut board = start();
    find(&mut board);
    board.answer(&exit(1));
    board.expect_result(Err(Error::Preparation(report("Text"))));

    let mut board = start();
    board.answer(&[failure(FailureCode::PermissionDenied)]);
    board.expect_result(Err(refused(FailureCode::PermissionDenied)));
}

#[test]
fn a_change_keeps_the_other_fields() {
    let mut board = Board::new(change_settings(Settings {
        time_zone: Some(TimeZone {
            name: None,
            rule: "UTC0".into(),
        }),
        ..time_servers(&["time.example.com"])
    }));
    board.answer_path(
        TIME_ZONE,
        &format!(r#"{{"$schema":"Text","name":"Europe/Paris","time_zone":"{PARIS}"}}"#),
    );
    board.expect_write(TIME_ZONE, "644", r#"{"$schema":"Text","time_zone":"UTC0"}"#);
    board.answer_path(
        TIME_SERVERS,
        r#"{"servers":["a"],"resync_interval_seconds":600}"#,
    );
    board.expect_write(
        TIME_SERVERS,
        "644",
        r#"{"resync_interval_seconds":600,"servers":["time.example.com"]}"#,
    );
    // The host name has no change, so the procedure does not read it.
    board.expect_result(Ok(true));
}

#[test]
fn a_file_that_is_missing_or_damaged_is_replaced() {
    let other_type = r#"{"$schema":"Text","enabled":"yes","host_name":"kitchen"}"#;
    for content in [None, Some("{"), Some("[]"), Some(other_type)] {
        let mut board = Board::new(change_settings(host_name("kitchen")));
        match content {
            Some(content) => board.answer_path(HOST_NAME, content),
            None => board.answer_missing(HOST_NAME),
        }
        board.expect_write(HOST_NAME, "644", r#"{"host_name":"kitchen"}"#);
        board.expect_result(Ok(true));
    }
}

#[test]
fn a_setting_that_the_device_does_not_store_is_an_error() {
    let mut board = Board::new(change_settings(host_name("kitchen")));
    board.answer_missing(HOST_NAME);
    board.answer_missing(&format!("{HOST_NAME}.transfer"));
    assert!(board.request().starts_with("write"));
    board.answer(&[failure(FailureCode::Failed)]);
    board.expect_result(Err(Error::NotStored(report("Text"))));
}

#[test]
fn a_value_that_the_device_has_is_not_written() {
    let mut board = Board::new(change_settings(host_name("kitchen")));
    board.answer_path(HOST_NAME, r#"{"enabled":false,"host_name":"kitchen"}"#);
    board.expect_result(Ok(false));

    let mut board = Board::new(change_settings(Settings::default()));
    board.expect_result(Ok(false));

    // One changed setting is sufficient for a restart.
    let mut board = Board::new(change_settings(Settings {
        time_servers: time_servers(&["a"]).time_servers,
        ..host_name("kitchen")
    }));
    board.answer_missing(TIME_SERVERS);
    board.expect_write(TIME_SERVERS, "644", r#"{"servers":["a"]}"#);
    board.answer_path(HOST_NAME, r#"{"host_name":"kitchen"}"#);
    board.expect_result(Ok(true));
}

/// The service would refuse the complete file.
#[test]
fn a_file_that_would_be_too_large_is_not_written() {
    let mut board = Board::new(change_settings(host_name("kitchen")));
    let other = "a".repeat(480);
    board.answer_path(HOST_NAME, &format!(r#"{{"other":"{other}"}}"#));
    board.expect_result(Err(Error::InvalidSetting(Setting::HostName)));
}

#[test]
fn a_value_that_the_device_would_refuse_sends_no_request() {
    let time_zone = |name: Option<&str>, rule: &str| Settings {
        time_zone: Some(TimeZone {
            name: name.map(Into::into),
            rule: rule.into(),
        }),
        // The other settings do not change either.
        ..host_name("kitchen")
    };
    let long = "a".repeat(254);
    // The number of characters of `hour` changes the length of the rule.
    let long_rule = |hour: &str| {
        let names = "<AAAAAAA>-010:00:00<BBBBBBB>-011:00:00";
        time_zone(None, &format!("{names},M10.5.0/{hour},M3.5.0/02:00:00"))
    };
    for (settings, setting) in [
        (time_zone(None, ""), Setting::TimeZone),
        (time_zone(None, "Europe/Paris"), Setting::TimeZone),
        (time_zone(Some("Paris\""), PARIS), Setting::TimeZone),
        (long_rule("02"), Setting::TimeZone),
        (time_servers(&[]), Setting::TimeServers),
        (time_servers(&["a", "b", "c", "d"]), Setting::TimeServers),
        (time_servers(&["a", ""]), Setting::TimeServers),
        (time_servers(&["a b"]), Setting::TimeServers),
        (time_servers(&[&long]), Setting::TimeServers),
        (host_name(""), Setting::HostName),
        (host_name("-a"), Setting::HostName),
        (host_name("a-"), Setting::HostName),
        (host_name("a.local"), Setting::HostName),
        (host_name(&long[..64]), Setting::HostName),
    ] {
        let mut board = Board::new(change_settings(settings));
        board.expect_result(Err(Error::InvalidSetting(setting)));
    }

    // The longest values.
    let mut board = Board::new(change_settings(long_rule("2")));
    board.answer_missing(TIME_ZONE);
    let mut board = Board::new(change_settings(host_name(&long[..63])));
    board.answer_missing(HOST_NAME);
    let mut board = Board::new(change_settings(time_servers(&[&long[..253]; 3])));
    board.answer_missing(TIME_SERVERS);
    board.answer_missing(&format!("{TIME_SERVERS}.transfer"));
    assert!(board.request().ends_with(" 781 644"));
}

/// The password is made here: a text in the code looks like a secret.
fn password(length: usize, character: char) -> String {
    core::iter::repeat_n(character, length).collect()
}

pub(super) fn wifi(name: &str, password: Option<String>) -> Wifi {
    Wifi {
        name: name.into(),
        password: password.map(Into::into),
    }
}

#[test]
fn a_wifi_network_is_saved_for_the_driver() {
    let text = password(31, '"') + &password(32, '\\');
    let mut board = Board::new(set_wifi(wifi("Caf\u{e9} \\\u{1}", Some(text.clone()))));
    let credential = text.replace('\\', "\\\\").replace('"', "\\\"");
    board.expect_write(
        WIFI,
        "600",
        &format!(
            r#"{{"version":1,"ssid":"Caf{} \\\u0001","authentication":"wpa2_personal","credential":"{credential}"}}"#,
            '\u{e9}'
        ),
    );
    board.expect_result(Ok(()));

    let mut board = Board::new(set_wifi(wifi("Open", None)));
    board.expect_write(
        WIFI,
        "600",
        r#"{"version":1,"ssid":"Open","authentication":"open","credential":""}"#,
    );
    board.expect_result(Ok(()));
}

#[test]
fn a_wifi_network_that_the_driver_would_refuse_sends_no_request() {
    let valid = || Some(password(8, 'a'));
    for name in ["", "a\nb", "a\rb", "a\0b", &"a".repeat(33)] {
        let mut board = Board::new(set_wifi(wifi(name, valid())));
        board.expect_result(Err(Error::InvalidSetting(Setting::WifiName)));
    }
    for (length, character) in [
        (0, 'a'),
        (7, 'a'),
        (8, '\n'),
        (8, '\u{e9}'),
        (64, 'g'),
        (65, 'a'),
    ] {
        let secret = password(length, character);
        let mut board = Board::new(set_wifi(wifi("Home", Some(secret))));
        board.expect_result(Err(Error::InvalidSetting(Setting::WifiPassword)));
    }
    let mut board = Board::new(set_wifi(wifi("Home", Some(password(64, 'a')))));
    board.answer_missing(&format!("{WIFI}.transfer"));
    assert!(board.request().starts_with("write"));
}

/// The longest values must not move the password to a second allocation.
#[test]
fn the_file_of_a_network_fits_its_first_allocation() {
    let longest = wifi(&"\u{1}".repeat(32), Some(password(63, '"')));
    let content = longest.encode();
    assert!(content.len() < content.capacity());
    assert_eq!(content.capacity(), 512);
}

#[test]
fn a_restart_ends_the_session() {
    let start = || {
        let mut board = Board::new(restart());
        board.expect("run command_line_shell -c reboot");
        board.answer(&[Message::Done]);
        board
    };
    // The device stops before it sends the status.
    let mut board = start();
    board.advance(Duration::from_secs(9));
    assert_eq!(board.result, None);
    board.advance(Duration::from_secs(10));
    assert_eq!(board.result, Some(Ok(())));

    let exit = |status| {
        [
            Message::Data { data: b"Text" },
            Message::Exited {
                status,
                output_size: 4,
            },
        ]
    };
    let mut board = start();
    board.answer(&exit(0));
    assert_eq!(board.session.status(), None);
    assert_eq!(board.session.output(), [console_protocol::INTERRUPT]);
    board.expect_result(Ok(()));

    let mut board = start();
    board.answer(&exit(1));
    board.expect_result(Err(Error::NotRestarted(report("Text"))));

    let mut board = Board::new(restart());
    board.expect("run command_line_shell -c reboot");
    board.answer(&[failure(FailureCode::PermissionDenied)]);
    board.expect_result(Err(refused(FailureCode::PermissionDenied)));
}
