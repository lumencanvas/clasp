//! 4.5 command lines start, read as 4.5 read them.

use super::*;
use std::path::PathBuf;

fn read(config: &mut RelayConfig) -> Vec<String> {
    config.read_as_4x_from(&[]).unwrap()
}

fn warned(warnings: &[String], text: &str) -> bool {
    warnings.iter().any(|w| w.contains(text))
}

/// What the 4.5 Marketplace setup could write: auth without an app config,
/// tokens without expiry, plaintext MQTT and OSC, a zero snapshot interval.
#[cfg(all(feature = "mqtt-server", feature = "osc-server"))]
#[test]
fn a_4_5_marketplace_command_line_starts_as_4_5_did() {
    let mut config = RelayConfig {
        auth_port: Some(7350),
        token_ttl: 0,
        mqtt_port: Some(1883),
        osc_port: Some(8000),
        persist: Some(PathBuf::from("state.json")),
        persist_interval: 0,
        ..Default::default()
    };
    let warnings = read(&mut config);

    assert_eq!(config.token_ttl, NO_EXPIRY_TOKEN_TTL);
    assert_eq!(config.persist_interval, 30);
    let scopes = &config.app_config.as_ref().expect("full access").scopes;
    assert_eq!(scopes, &["read:/**", "write:/**"]);
    assert!(config.listen.allow_plaintext_mqtt);
    assert!(config.listen.allow_unauthenticated_osc);
    for text in [
        "--token-ttl 0",
        "--persist-interval 0",
        "read:/** and write:/**",
        "--mqtt-tls",
        "--allow-unauthenticated-osc",
    ] {
        assert!(
            warned(&warnings, text),
            "no warning about {text}: {warnings:#?}"
        );
    }

    assert_eq!(config.validate_startup(), Ok(()));
    assert_eq!(config.auth.check(), Ok(()));
    assert_eq!(config.listen.check(true), Ok(()));
}

#[test]
fn a_5_0_command_line_gets_no_warning() {
    let mut open = RelayConfig::default();
    assert_eq!(read(&mut open), Vec::<String>::new());
}

#[cfg(feature = "mqtt-server")]
#[test]
fn a_5_0_authenticated_command_line_with_mqtts_gets_no_warning() {
    let dir = tempfile::tempdir().unwrap();
    let mut authenticated = RelayConfig {
        auth_port: Some(7350),
        app_config: Some(serde_json::from_str(r#"{"scopes": ["read:/a/**"]}"#).unwrap()),
        mqtt_port: Some(8883),
        mqtt_tls: true,
        cert: Some(dir.path().join("c.pem")),
        key: Some(dir.path().join("k.pem")),
        ..Default::default()
    };
    assert_eq!(read(&mut authenticated), Vec::<String>::new());
    assert_eq!(authenticated.app_config.unwrap().scopes, ["read:/a/**"]);
}

#[test]
fn auth_with_guest_and_register_off_needs_no_app_config() {
    let mut config = RelayConfig {
        auth_port: Some(7350),
        ..Default::default()
    };
    config.auth.no_guest = true;
    config.auth.no_register = true;
    assert_eq!(read(&mut config), Vec::<String>::new());
    assert!(config.app_config.is_none());
}

#[test]
fn the_one_json_file_of_a_directory_is_the_app_config() {
    let empty = tempfile::tempdir().unwrap();
    let several = tempfile::tempdir().unwrap();
    std::fs::write(several.path().join("a.json"), "{}").unwrap();
    std::fs::write(several.path().join("b.json"), "{}").unwrap();
    let one = tempfile::tempdir().unwrap();
    std::fs::write(one.path().join("notes.txt"), "not json").unwrap();
    let chat = one.path().join("chat.json");
    std::fs::write(&chat, include_str!("../../../config/chat.json")).unwrap();

    let mut config = RelayConfig::default();
    let dirs = [empty.path(), several.path(), one.path()].map(PathBuf::from);
    let warnings = config.read_as_4x_from(&dirs).unwrap();

    assert!(!config.app_config.expect("found").write_rules.is_empty());
    assert!(warned(&warnings, "several JSON files"), "{warnings:#?}");
    assert!(
        warned(&warnings, &format!("Pass --app-config {}", chat.display())),
        "{warnings:#?}"
    );
}

#[test]
fn a_found_app_config_that_does_not_parse_stops_the_relay() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("broken.json"), "{").unwrap();
    let mut config = RelayConfig::default();
    let err = config
        .read_as_4x_from(&[dir.path().to_path_buf()])
        .unwrap_err();
    assert!(err.contains("broken.json"), "{err}");
}

#[test]
fn a_given_app_config_is_not_looked_for() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("other.json"), "{}").unwrap();
    let mut config = RelayConfig {
        app_config: Some(serde_json::from_str(r#"{"scopes": ["read:/a/**"]}"#).unwrap()),
        ..Default::default()
    };
    let warnings = config.read_as_4x_from(&[dir.path().to_path_buf()]).unwrap();
    assert_eq!(warnings, Vec::<String>::new());
    assert_eq!(config.app_config.unwrap().scopes, ["read:/a/**"]);
}

/// 4.5 used --cert and --key for QUIC only.
#[test]
fn certificates_nothing_uses_are_warned_about() {
    let mut config = RelayConfig {
        cert: Some("c.pem".into()),
        key: Some("k.pem".into()),
        ..Default::default()
    };
    let warnings = read(&mut config);
    assert!(
        warned(&warnings, "--cert and --key are not used"),
        "{warnings:#?}"
    );
    assert!(!config.mqtt_tls, "MQTT stays plaintext, as in 4.5");
}

#[test]
fn token_options_without_auth_are_warned_about() {
    let mut config = RelayConfig {
        trust_anchor: vec!["root.pub".into()],
        registry_db: Some("e.db".into()),
        ..Default::default()
    };
    let warnings = read(&mut config);
    for flag in ["--trust-anchor", "--registry-db"] {
        assert!(warned(&warnings, flag), "{warnings:#?}");
    }
}

#[cfg(not(any(feature = "journal", feature = "rules")))]
#[test]
fn a_flag_for_an_unbuilt_feature_is_dropped() {
    let mut config = RelayConfig {
        journal: Some("j.db".into()),
        rules: Some("r.json".into()),
        ..Default::default()
    };
    let warnings = read(&mut config);
    assert!(config.journal.is_none() && config.rules.is_none());
    assert!(warned(&warnings, "--features journal"), "{warnings:#?}");
    assert!(warned(&warnings, "--features rules"), "{warnings:#?}");
}

#[test]
fn mqtt_tls_needs_certificates_and_a_port() {
    let config = RelayConfig {
        mqtt_port: Some(8883),
        mqtt_tls: true,
        ..Default::default()
    };
    assert!(config.validate_startup().unwrap_err().contains("--cert"));
    let config = RelayConfig {
        mqtt_tls: true,
        cert: Some("c.pem".into()),
        key: Some("k.pem".into()),
        ..Default::default()
    };
    assert!(config
        .validate_startup()
        .unwrap_err()
        .contains("--mqtt-port"));
}
