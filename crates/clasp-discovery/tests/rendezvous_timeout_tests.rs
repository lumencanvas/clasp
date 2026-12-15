//! `RendezvousServer::serve` does not let a client hold a connection open.

#![cfg(feature = "rendezvous")]

use clasp_discovery::rendezvous::{RendezvousConfig, RendezvousServer};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const HEADER_READ: Duration = Duration::from_millis(300);

async fn start() -> (String, tokio::task::JoinHandle<()>) {
    let port = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let addr = format!("127.0.0.1:{port}");
    let server = RendezvousServer::new(RendezvousConfig {
        header_read_timeout: HEADER_READ,
        ..Default::default()
    });
    let serving = addr.clone();
    let handle = tokio::spawn(async move {
        let _ = server.serve(&serving).await;
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    (addr, handle)
}

/// Read until the server closes the connection, or panic after `within`.
async fn closed_within(stream: &mut TcpStream, within: Duration) -> Vec<u8> {
    let mut all = Vec::new();
    tokio::time::timeout(within, stream.read_to_end(&mut all))
        .await
        .expect("the server kept the connection open")
        .ok();
    all
}

#[tokio::test]
async fn a_client_that_sends_nothing_is_dropped() {
    let (addr, server) = start().await;
    let mut stream = TcpStream::connect(&addr).await.unwrap();
    let started = Instant::now();
    let reply = closed_within(&mut stream, HEADER_READ * 5).await;
    assert!(reply.is_empty());
    assert!(started.elapsed() >= HEADER_READ / 2);
    server.abort();
}

#[tokio::test]
async fn a_client_that_stops_mid_headers_is_dropped() {
    let (addr, server) = start().await;
    let mut stream = TcpStream::connect(&addr).await.unwrap();
    stream
        .write_all(b"GET /api/v1/health HTTP/1.1\r\nHost: x\r\n")
        .await
        .unwrap();
    closed_within(&mut stream, HEADER_READ * 5).await;
    server.abort();
}

#[tokio::test]
async fn a_connection_carries_one_request() {
    let (addr, server) = start().await;
    let mut stream = TcpStream::connect(&addr).await.unwrap();
    stream
        .write_all(b"GET /api/v1/health HTTP/1.1\r\nHost: x\r\n\r\n")
        .await
        .unwrap();
    let reply = closed_within(&mut stream, Duration::from_secs(2)).await;
    let reply = String::from_utf8_lossy(&reply);
    assert!(reply.starts_with("HTTP/1.1 200"), "{reply}");
    server.abort();
}
