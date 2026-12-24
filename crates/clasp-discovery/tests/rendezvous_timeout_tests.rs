//! `RendezvousServer::serve` does not let a client hold a connection open.

#![cfg(feature = "rendezvous")]

use clasp_discovery::rendezvous::{RendezvousConfig, RendezvousServer};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const HEADER_READ: Duration = Duration::from_millis(300);

async fn start() -> (String, tokio::task::JoinHandle<()>) {
    start_with(RendezvousConfig {
        header_read_timeout: HEADER_READ,
        ..Default::default()
    })
    .await
}

async fn start_with(config: RendezvousConfig) -> (String, tokio::task::JoinHandle<()>) {
    let port = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let addr = format!("127.0.0.1:{port}");
    let server = RendezvousServer::new(config);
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

/// A client that asks for a large answer and never reads it cannot hold
/// the connection: the server gives up on the write. The answer (about
/// 7 MB) is larger than Linux lets the kernel buffer for one connection
/// (send buffers grow to 4 MB), so the write cannot finish on its own.
/// Not on Windows: its loopback buffered all 7 MB on CI, so a reader that
/// never reads cannot stall the write there.
#[cfg(not(windows))]
#[tokio::test]
async fn a_client_that_never_reads_its_answer_is_dropped() {
    use clasp_discovery::rendezvous::{DeviceRegistration, RendezvousClient};
    let request = Duration::from_millis(400);
    let (addr, server) = start_with(RendezvousConfig {
        header_read_timeout: HEADER_READ,
        request_timeout: request,
        max_devices_per_source: 0,
        max_body_bytes: 8192,
        ..Default::default()
    })
    .await;
    let client = RendezvousClient::new(&format!("http://{addr}"));
    for i in 0..1000 {
        let mut registration = DeviceRegistration {
            name: format!("device {i}"),
            ..Default::default()
        };
        registration
            .metadata
            .insert("pad".to_string(), "x".repeat(7000));
        client.register(registration).await.unwrap();
    }
    let ask = b"GET /api/v1/discover?limit=1000 HTTP/1.1\r\nHost: x\r\n\r\n";

    // The whole answer, read at once.
    let mut reader = TcpStream::connect(&addr).await.unwrap();
    reader.write_all(ask).await.unwrap();
    let full = closed_within(&mut reader, Duration::from_secs(5))
        .await
        .len();
    assert!(full > 6_000_000, "answer of {full} bytes");

    // Not read until long after every timeout.
    let socket = tokio::net::TcpSocket::new_v4().unwrap();
    socket.set_recv_buffer_size(4096).unwrap();
    let mut stalled = socket.connect(addr.parse().unwrap()).await.unwrap();
    stalled.write_all(ask).await.unwrap();
    tokio::time::sleep(HEADER_READ + request * 2 + Duration::from_secs(1)).await;
    let mut got = 0;
    let mut chunk = vec![0u8; 65536];
    loop {
        match tokio::time::timeout(Duration::from_secs(5), stalled.read(&mut chunk)).await {
            Ok(Ok(0)) | Ok(Err(_)) => break,
            Ok(Ok(n)) => got += n,
            Err(_) => panic!("the server kept the connection open"),
        }
    }
    assert!(
        got < full,
        "the server finished writing ({got} of {full} bytes)"
    );
    server.abort();
}
