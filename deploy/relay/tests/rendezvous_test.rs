//! Rendezvous on the relay: off unless asked for, and with auth on, it
//! takes the relay's tokens.

#![cfg(feature = "rendezvous")]

mod common;

use common::{free_port, RelayProcess};
use std::io::{Read, Write};
use std::time::{Duration, Instant};

/// The status code of a request, or `None` if nothing listens.
fn status(port: u16, method: &str, path: &str, token: Option<&str>, body: &str) -> Option<u16> {
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).ok()?;
    let auth = token
        .map(|t| format!("Authorization: Bearer {t}\r\n"))
        .unwrap_or_default();
    let request = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\n{auth}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes()).ok()?;
    let mut response = String::new();
    stream.read_to_string(&mut response).ok()?;
    response.split(' ').nth(1)?.parse().ok()
}

fn wait_for(port: u16) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while std::net::TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(Instant::now() < deadline, "rendezvous never listened");
        std::thread::sleep(Duration::from_millis(25));
    }
}

const DEVICE: &str = r#"{"name":"d","endpoints":{"ws":"ws://d.local:7330"}}"#;

#[test]
fn rendezvous_is_off_by_default() {
    let relay = RelayProcess::start(&[]);
    assert!(!relay.log().contains("Rendezvous:"), "{}", relay.log());
}

#[test]
fn with_auth_rendezvous_needs_a_relay_token() {
    let dir = tempfile::tempdir().unwrap();
    let admin = dir.path().join("admin-token");
    let port = free_port();
    let relay = RelayProcess::start(&[
        "--auth-port",
        &free_port().to_string(),
        "--auth-db",
        dir.path().join("auth.db").to_str().unwrap(),
        "--no-guest",
        "--no-register",
        "--admin-token",
        admin.to_str().unwrap(),
        "--rendezvous-port",
        &port.to_string(),
    ]);
    wait_for(port);
    let register = |token| status(port, "POST", "/api/v1/register", token, DEVICE);
    assert_eq!(register(None), Some(401), "{}", relay.log());
    assert_eq!(register(Some("cpsk_not_a_token")), Some(401));
    assert_eq!(status(port, "GET", "/api/v1/discover", None, ""), Some(401));
    let token = std::fs::read_to_string(&admin).unwrap();
    assert_eq!(register(Some(token.trim())), Some(201), "{}", relay.log());
}

#[test]
fn open_rendezvous_caps_registrations_per_source() {
    let port = free_port();
    let relay = RelayProcess::start(&["--rendezvous-port", &port.to_string()]);
    wait_for(port);
    for _ in 0..10 {
        assert_eq!(
            status(port, "POST", "/api/v1/register", None, DEVICE),
            Some(201),
            "{}",
            relay.log()
        );
    }
    assert_eq!(
        status(port, "POST", "/api/v1/register", None, DEVICE),
        Some(429)
    );
}
