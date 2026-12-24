//! The admin API (token revocation, entity registry, journal queries) is
//! served only on `--admin-port`, which listens on 127.0.0.1 unless told
//! otherwise, and never on the public auth port.

#![cfg(feature = "registry")]

mod common;

use common::{free_port, RelayProcess};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

/// Send one HTTP/1.1 request to 127.0.0.1:`port` and return the status.
fn status(port: u16, method: &str, path: &str, bearer: Option<&str>, body: &str) -> u16 {
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut stream = loop {
        match TcpStream::connect(("127.0.0.1", port)) {
            Ok(stream) => break stream,
            Err(_) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => panic!("port {port} never opened: {e}"),
        }
    };
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let auth = bearer
        .map(|t| format!("Authorization: Bearer {t}\r\n"))
        .unwrap_or_default();
    write!(
        stream,
        "{method} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n{auth}\
         Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut reply = String::new();
    let _ = stream.read_to_string(&mut reply);
    reply
        .split(' ')
        .nth(1)
        .and_then(|code| code.parse().ok())
        .unwrap_or_else(|| panic!("no HTTP status in {reply:?}"))
}

#[test]
fn admin_routes_are_on_the_admin_port_only() {
    let auth_port = free_port();
    let admin_port = free_port();
    let relay = RelayProcess::start(&[
        "--auth-port",
        &auth_port.to_string(),
        "--auth-db",
        "auth.db",
        "--no-guest",
        "--no-register",
        "--admin-token",
        "admin.token",
        "--registry-db",
        "registry.db",
        "--admin-port",
        &admin_port.to_string(),
    ]);
    let token_path = relay.dir().join("admin.token");
    let token = std::fs::read_to_string(&token_path).unwrap();
    let token = Some(token.trim());
    let revoke = r#"{"subject":"nobody"}"#;

    for (method, path, body) in [
        ("POST", "/auth/revoke", revoke),
        ("GET", "/api/entities", ""),
    ] {
        let public = status(auth_port, method, path, token, body);
        assert!(
            public == 404 || public == 405,
            "{method} {path} on the auth port: {public}"
        );
        assert_eq!(
            status(admin_port, method, path, token, body),
            200,
            "{method} {path} on the admin port"
        );
        assert_eq!(status(admin_port, method, path, None, body), 401);
    }
    // Public routes stay on the auth port.
    assert_eq!(
        status(auth_port, "GET", "/api/trust-anchors", None, ""),
        200
    );
}

#[test]
fn an_admin_port_without_auth_does_not_start() {
    let mut relay = RelayProcess::spawn(&["--admin-port", &free_port().to_string()]);
    let (status, _) = relay
        .wait_for_exit(Duration::from_secs(20))
        .unwrap_or_else(|| panic!("relay kept running:\n{}", relay.log()));
    assert!(!status.success());
    assert!(relay.log().contains("--admin-port"), "{}", relay.log());
}
