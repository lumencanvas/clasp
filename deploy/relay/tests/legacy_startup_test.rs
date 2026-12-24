//! A 4.5 command line starts, read as 4.5 read it, with a warning for each
//! option read so: what the 4.5 Marketplace setup and Docker image ran.

#![cfg(unix)]

mod common;

use clasp_client::Clasp;
use clasp_core::Value;
use common::{free_port, RelayProcess};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// Assert that the relay logs `text`.
fn logged(relay: &RelayProcess, text: &str) -> String {
    let log = relay.log_with(text);
    assert!(log.contains(text), "no {text:?} in the log:\n{log}");
    log
}

fn wait_for_port(port: u16, relay: &RelayProcess) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while std::net::TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(
            Instant::now() < deadline,
            "port never opened:\n{}",
            relay.log()
        );
        std::thread::sleep(Duration::from_millis(25));
    }
}

/// POST /auth/guest and return the token.
async fn guest(auth_port: u16) -> String {
    let body = r#"{"name":"old app"}"#;
    let request = format!(
        "POST /auth/guest HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", auth_port))
        .await
        .unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).await.unwrap();
    let (head, json) = response.split_once("\r\n\r\n").unwrap();
    assert!(head.starts_with("HTTP/1.1 200"), "guest login: {response}");
    let json: serde_json::Value = serde_json::from_str(json.trim()).unwrap();
    json["token"].as_str().unwrap().to_string()
}

/// Auth without an app config, tokens that never expire, a zero snapshot
/// interval: 4.5 started, and a guest could read and write everything.
#[tokio::test]
async fn a_4_5_auth_command_line_starts_and_a_guest_has_full_access() {
    let dir = tempfile::tempdir().unwrap();
    let auth_port = free_port();
    let relay = RelayProcess::start(&[
        "--auth-port",
        &auth_port.to_string(),
        "--auth-db",
        dir.path().join("auth.db").to_str().unwrap(),
        "--token-ttl",
        "0",
        "--persist",
        dir.path().join("state.json").to_str().unwrap(),
        "--persist-interval",
        "0",
    ]);
    wait_for_port(auth_port, &relay);
    for text in [
        "read:/** and write:/**",
        "--token-ttl 0",
        "--persist-interval 0",
    ] {
        logged(&relay, text);
    }

    let token = guest(auth_port).await;
    let client = Clasp::builder(&relay.url())
        .name("old app")
        .token(&token)
        .reconnect(false)
        .connect()
        .await
        .unwrap_or_else(|e| panic!("connect: {e}\n{}", relay.log()));
    client.set("/anything/at/all", 7).await.unwrap();
    assert_eq!(client.get("/anything/at/all").await.unwrap(), Value::Int(7));
    client.close().await;
}

/// The Docker image holds `/etc/clasp/chat.json`, and 4.5 used the one JSON
/// file it found there or in `./config` without `--app-config`.
#[test]
fn the_one_app_config_in_the_working_directory_is_used() {
    let relay = RelayProcess::start_with(&[], |dir| {
        std::fs::create_dir(dir.join("config")).unwrap();
        std::fs::copy(
            concat!(env!("CARGO_MANIFEST_DIR"), "/config/chat.json"),
            dir.join("config").join("chat.json"),
        )
        .unwrap();
    });
    logged(&relay, "Pass --app-config ./config/chat.json");
}

#[test]
fn a_found_app_config_that_does_not_parse_stops_the_relay() {
    let mut relay = RelayProcess::spawn_with(&[], |dir| {
        std::fs::create_dir(dir.join("config")).unwrap();
        std::fs::write(dir.join("config").join("app.json"), "not json").unwrap();
    });
    let (status, _) = relay
        .wait_for_exit(Duration::from_secs(20))
        .unwrap_or_else(|| panic!("relay kept running:\n{}", relay.log()));
    assert!(!status.success());
    assert!(relay.log().contains("app.json"), "{}", relay.log());
}

#[test]
fn an_admin_token_file_without_a_clasp_token_is_ignored() {
    let dir = tempfile::tempdir().unwrap();
    let token = dir.path().join("admin-token");
    std::fs::write(&token, "0123456789abcdef").unwrap();
    let relay = RelayProcess::start(&[
        "--auth-port",
        &free_port().to_string(),
        "--auth-db",
        dir.path().join("auth.db").to_str().unwrap(),
        "--no-guest",
        "--no-register",
        "--admin-token",
        token.to_str().unwrap(),
    ]);
    let log = logged(&relay, "does not hold a CLASP token");
    assert!(!log.contains("0123456789abcdef"), "the log shows the file");
}

#[test]
fn options_that_do_nothing_are_warned_about() {
    let relay = RelayProcess::start(&["--cert", "c.pem", "--key", "k.pem"]);
    logged(&relay, "--cert and --key are not used");
}

#[cfg(all(feature = "caps", feature = "registry"))]
#[test]
fn token_options_on_an_open_relay_are_warned_about() {
    let relay = RelayProcess::start(&["--trust-anchor", "root.pub", "--registry-db", "e.db"]);
    logged(&relay, "--trust-anchor has no effect without --auth-port");
    logged(&relay, "--registry-db has no effect without --auth-port");
}

#[cfg(not(any(feature = "journal", feature = "rules")))]
#[test]
fn a_flag_for_an_unbuilt_feature_is_ignored() {
    let relay = RelayProcess::start(&["--journal", "j.db", "--rules", "r.json"]);
    logged(&relay, "--features journal");
    logged(&relay, "--features rules");
}

/// 4.5 let a later rule with the same id replace the earlier one.
#[cfg(feature = "rules")]
#[test]
fn a_rules_file_with_a_repeated_id_starts() {
    let relay = RelayProcess::start_with(&["--rules", "rules.json"], |dir| {
        let rule = r#"{"id": "fan", "trigger": {"type": "on_change", "pattern": "/a"},
                       "actions": [{"type": "set", "address": "/b", "value": 1}]}"#;
        std::fs::write(dir.join("rules.json"), format!("[{rule}, {rule}]")).unwrap();
    });
    logged(&relay, "rule 1 (fan) replaces rule 0");
}
