//! Startup waits for a NATS server that is not up yet, and gives up after
//! its deadline.

#![cfg(feature = "nats")]

use clasp_relay::config::RelayConfig;
use clasp_relay::nats_connect::connect;
use std::time::{Duration, Instant};

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

#[tokio::test]
async fn an_unreachable_server_fails_after_the_wait() {
    let url = format!("nats://127.0.0.1:{}", free_port());
    let started = Instant::now();
    let result = connect(&RelayConfig::default(), &url, "pod", Duration::from_secs(2)).await;
    let error = format!("{:#}", result.err().expect("no server, no bus"));
    assert!(error.contains("Failed to connect to NATS"), "{error}");
    assert!(
        started.elapsed() >= Duration::from_millis(1500),
        "gave up after {:?}",
        started.elapsed()
    );
}

/// A server that comes up a second after the relay starts is connected to.
#[tokio::test]
#[ignore = "requires NATS_SERVER_BIN pointing at a nats-server binary"]
async fn a_server_that_starts_late_is_waited_for() {
    let bin = std::env::var("NATS_SERVER_BIN").expect("NATS_SERVER_BIN");
    let port = free_port();
    let url = format!("nats://127.0.0.1:{port}");
    let server = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(1));
        std::process::Command::new(bin)
            .args(["-a", "127.0.0.1", "-p", &port.to_string()])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("start nats-server")
    });
    let result = connect(
        &RelayConfig::default(),
        &url,
        "pod",
        Duration::from_secs(20),
    )
    .await;
    let mut child = server.join().unwrap();
    let _ = child.kill();
    let _ = child.wait();
    assert!(result.is_ok(), "{:?}", result.err());
}
