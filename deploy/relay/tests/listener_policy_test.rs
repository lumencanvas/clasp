//! Listeners that would get around authentication. MQTT clients send their
//! token as the password, so an authenticated relay warns unless MQTT is
//! served over TLS (`--mqtt-tls` with `--cert` and `--key`) or plaintext is
//! accepted with `--allow-plaintext-mqtt`; OSC has no authentication at
//! all, so it warns unless told `--allow-unauthenticated-osc`. A 4.5 relay
//! served both, so they start.

#![cfg(all(feature = "mqtt-server", feature = "osc-server"))]

mod common;

use common::{free_port, RelayProcess};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

/// MQTT 3.1.1 CONNECT, client id "t", clean session, no login.
const CONNECT: [u8; 15] = [
    0x10, 13, 0, 4, b'M', b'Q', b'T', b'T', 4, 0x02, 0, 60, 0, 1, b't',
];

/// Arguments for an authenticated relay with an auth server that needs no
/// app config.
fn authenticated(dir: &tempfile::TempDir) -> Vec<String> {
    vec![
        "--auth-port".into(),
        free_port().to_string(),
        "--auth-db".into(),
        dir.path().join("auth.db").to_string_lossy().into_owned(),
        "--no-guest".into(),
        "--no-register".into(),
    ]
}

/// Start a relay with `args` and assert that it warns about `flag`.
fn warned(args: &[String], flag: &str) -> RelayProcess {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let relay = RelayProcess::start(&args);
    let log = relay.log_with(flag);
    assert!(log.contains(flag), "{log}");
    relay
}

/// The first byte the MQTT port answers a CONNECT with (None: it closed).
fn first_reply_byte(port: u16) -> Option<u8> {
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
    let mut byte = [0u8; 1];
    match stream.read(&mut byte) {
        Ok(1) => Some(byte[0]),
        _ => None,
    }
}

#[test]
fn plaintext_mqtt_on_an_authenticated_relay_starts_with_a_warning() {
    let dir = tempfile::tempdir().unwrap();
    let mqtt_port = free_port();
    let mut args = authenticated(&dir);
    args.extend(["--mqtt-port".into(), mqtt_port.to_string()]);
    let _relay = warned(&args, "--allow-plaintext-mqtt");
    // A CONNACK (refusing the missing token) in the clear.
    assert_eq!(first_reply_byte(mqtt_port), Some(0x20));
}

#[test]
fn osc_on_an_authenticated_relay_starts_with_a_warning() {
    let dir = tempfile::tempdir().unwrap();
    let mut args = authenticated(&dir);
    args.extend(["--osc-port".into(), free_port().to_string()]);
    let _relay = warned(&args, "--allow-unauthenticated-osc");
}

#[test]
fn the_opt_outs_start() {
    let dir = tempfile::tempdir().unwrap();
    let mqtt_port = free_port();
    let mut args = authenticated(&dir);
    args.extend([
        "--mqtt-port".into(),
        mqtt_port.to_string(),
        "--allow-plaintext-mqtt".into(),
        "--osc-port".into(),
        free_port().to_string(),
        "--allow-unauthenticated-osc".into(),
    ]);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let relay = RelayProcess::start(&args);
    // A CONNACK (refusing the missing token) in the clear.
    assert_eq!(first_reply_byte(mqtt_port), Some(0x20));
    // The warnings come before the listeners, so once the MQTT line is in
    // the log, a warning would be too.
    let log = relay.log_with("mqtt://");
    assert!(log.contains("mqtt://"), "{log}");
    assert!(!log.contains("MQTT on an authenticated relay"), "{log}");
    assert!(!log.contains("OSC takes no tokens"), "{log}");
}

/// In 4.5 `--cert` and `--key` were for QUIC only, so a relay given them
/// for QUIC keeps serving MQTT in the clear.
#[test]
fn a_certificate_without_mqtt_tls_leaves_mqtt_plaintext() {
    let dir = tempfile::tempdir().unwrap();
    let generated = rcgen::generate_simple_self_signed(vec!["localhost".to_string()]).unwrap();
    let cert = dir.path().join("cert.pem");
    let key = dir.path().join("key.pem");
    std::fs::write(&cert, generated.cert.pem()).unwrap();
    std::fs::write(&key, generated.key_pair.serialize_pem()).unwrap();
    let mqtt_port = free_port();
    let relay = RelayProcess::start(&[
        "--mqtt-port",
        &mqtt_port.to_string(),
        "--cert",
        cert.to_str().unwrap(),
        "--key",
        key.to_str().unwrap(),
    ]);
    assert_eq!(first_reply_byte(mqtt_port), Some(0x20), "{}", relay.log());
    let log = relay.log_with("mqtt://");
    assert!(log.contains("mqtt://"), "{log}");
}

#[test]
fn with_mqtt_tls_mqtt_speaks_only_tls() {
    let dir = tempfile::tempdir().unwrap();
    let generated = rcgen::generate_simple_self_signed(vec!["localhost".to_string()]).unwrap();
    let cert = dir.path().join("cert.pem");
    let key = dir.path().join("key.pem");
    std::fs::write(&cert, generated.cert.pem()).unwrap();
    std::fs::write(&key, generated.key_pair.serialize_pem()).unwrap();

    let mqtt_port = free_port();
    let mut args = authenticated(&dir);
    args.extend([
        "--mqtt-port".into(),
        mqtt_port.to_string(),
        "--cert".into(),
        cert.to_string_lossy().into_owned(),
        "--key".into(),
        key.to_string_lossy().into_owned(),
        "--mqtt-tls".into(),
    ]);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let relay = RelayProcess::start(&args);
    // A plaintext CONNECT fails the TLS handshake: a TLS alert (0x15) or
    // a closed connection, never a CONNACK.
    let reply = first_reply_byte(mqtt_port);
    assert!(
        matches!(reply, None | Some(0x15)),
        "{reply:?}\n{}",
        relay.log()
    );
    let log = relay.log_with("mqtts://");
    assert!(log.contains("mqtts://"), "{log}");
}

#[test]
fn an_open_relay_needs_no_opt_out() {
    let mqtt_port = free_port();
    let _relay = RelayProcess::start(&[
        "--mqtt-port",
        &mqtt_port.to_string(),
        "--osc-port",
        &free_port().to_string(),
    ]);
    assert_eq!(first_reply_byte(mqtt_port), Some(0x20));
}
