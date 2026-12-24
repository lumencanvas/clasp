//! `--allow-anonymous-mqtt` and `--mqtt-anonymous-scopes`: MQTT clients
//! that give no password connect to an authenticated relay, held to the
//! scopes given; without either flag they are refused, as before.

#![cfg(feature = "mqtt-server")]

mod common;

use common::{free_port, RelayProcess};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

/// MQTT 3.1.1 CONNECT, client id "t", clean session, no login.
const CONNECT: [u8; 15] = [
    0x10, 13, 0, 4, b'M', b'Q', b'T', b'T', 4, 0x02, 0, 60, 0, 1, b't',
];

/// Start an authenticated relay with MQTT on a free port and `extra` args.
fn relay(dir: &tempfile::TempDir, extra: &[&str]) -> (RelayProcess, u16) {
    let mqtt_port = free_port();
    let auth_port = free_port().to_string();
    let mqtt = mqtt_port.to_string();
    let db = dir.path().join("auth.db").to_string_lossy().into_owned();
    let mut args = vec![
        "--auth-port",
        &auth_port,
        "--auth-db",
        &db,
        "--no-guest",
        "--no-register",
        "--mqtt-port",
        &mqtt,
        "--allow-plaintext-mqtt",
    ];
    args.extend_from_slice(extra);
    (RelayProcess::start(&args), mqtt_port)
}

/// The CONNACK return code for a CONNECT without a login.
fn connack_code(port: u16) -> u8 {
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut stream = loop {
        match TcpStream::connect(("127.0.0.1", port)) {
            Ok(stream) => break stream,
            Err(_) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => panic!("MQTT port never opened: {e}"),
        }
    };
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    stream.write_all(&CONNECT).unwrap();
    let mut ack = [0u8; 4];
    stream.read_exact(&mut ack).unwrap();
    assert_eq!(ack[0], 0x20, "not a CONNACK: {ack:?}");
    ack[3]
}

#[test]
fn without_the_flag_a_client_without_a_password_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (_relay, port) = relay(&dir, &[]);
    assert_eq!(connack_code(port), 4, "bad user name or password");
}

#[test]
fn allow_anonymous_mqtt_lets_it_in_on_the_mqtt_namespace() {
    let dir = tempfile::tempdir().unwrap();
    let (relay, port) = relay(&dir, &["--allow-anonymous-mqtt"]);
    relay.log_with("MQTT clients without a password are let in with read:/mqtt/**,write:/mqtt/**");
    assert_eq!(connack_code(port), 0);
}

#[test]
fn anonymous_scopes_are_logged_and_let_it_in() {
    let dir = tempfile::tempdir().unwrap();
    let (relay, port) = relay(&dir, &["--mqtt-anonymous-scopes", "write:/mqtt/buck/**"]);
    relay.log_with("let in with write:/mqtt/buck/**");
    assert_eq!(connack_code(port), 0);
}

#[test]
fn anonymous_scopes_that_do_not_parse_stop_the_relay() {
    let dir = tempfile::tempdir().unwrap();
    let auth_port = free_port().to_string();
    let mqtt = free_port().to_string();
    let db = dir.path().join("auth.db").to_string_lossy().into_owned();
    let mut relay = RelayProcess::spawn(&[
        "--auth-port",
        &auth_port,
        "--auth-db",
        &db,
        "--mqtt-port",
        &mqtt,
        "--mqtt-anonymous-scopes",
        "nonsense",
    ]);
    let (status, _) = relay
        .wait_for_exit(Duration::from_secs(20))
        .unwrap_or_else(|| panic!("relay kept running:\n{}", relay.log()));
    assert!(!status.success());
    assert!(
        relay.log().contains("--mqtt-anonymous-scopes: nonsense"),
        "{}",
        relay.log()
    );
}

#[test]
fn anonymous_mqtt_without_an_mqtt_port_stops_the_relay() {
    let mut relay = RelayProcess::spawn(&["--allow-anonymous-mqtt"]);
    let (status, _) = relay
        .wait_for_exit(Duration::from_secs(20))
        .unwrap_or_else(|| panic!("relay kept running:\n{}", relay.log()));
    assert!(!status.success());
    assert!(relay.log().contains("need --mqtt-port"), "{}", relay.log());
}
