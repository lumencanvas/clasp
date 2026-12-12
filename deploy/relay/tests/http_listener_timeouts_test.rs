//! The relay's own HTTP listeners (auth, admin, health) close a connection
//! that sends nothing within the header timeout, so idle clients cannot
//! pile up connections.

mod common;

use clasp_relay::http_serve::HEADER_READ_TIMEOUT;
use common::{free_port, RelayProcess};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

fn connect(port: u16) -> TcpStream {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        match TcpStream::connect(("127.0.0.1", port)) {
            Ok(stream) => return stream,
            Err(_) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => panic!("port {port} never opened: {e}"),
        }
    }
}

#[test]
fn idle_connections_are_closed_on_every_http_port() {
    let auth_port = free_port();
    let admin_port = free_port();
    let health_port = free_port();
    let relay = RelayProcess::start(&[
        "--auth-port",
        &auth_port.to_string(),
        "--auth-db",
        "auth.db",
        "--no-guest",
        "--no-register",
        "--admin-port",
        &admin_port.to_string(),
        "--health-port",
        &health_port.to_string(),
    ]);

    let mut health = connect(health_port);
    health
        .write_all(b"GET /healthz HTTP/1.1\r\nHost: x\r\n\r\n")
        .unwrap();
    let mut reply = String::new();
    health
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    health.read_to_string(&mut reply).unwrap();
    assert!(reply.starts_with("HTTP/1.1 200"), "{reply}");

    let idle: Vec<_> = [auth_port, admin_port, health_port]
        .into_iter()
        .map(|port| {
            std::thread::spawn(move || {
                let mut stream = connect(port);
                stream
                    .set_read_timeout(Some(HEADER_READ_TIMEOUT + Duration::from_secs(5)))
                    .unwrap();
                let mut buf = [0u8; 16];
                // A closed connection reads 0; a timeout is an error.
                let closed = matches!(stream.read(&mut buf), Ok(0));
                (port, closed)
            })
        })
        .collect();
    for handle in idle {
        let (port, closed) = handle.join().unwrap();
        assert!(
            closed,
            "port {port} kept an idle connection\n{}",
            relay.log()
        );
    }
}
