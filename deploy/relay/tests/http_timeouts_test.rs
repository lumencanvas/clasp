//! Every HTTP listener of the relay is served with timeouts, so slow or
//! idle clients cannot hold connections open: headers must arrive within
//! the header timeout, and a request is answered 408 when it runs past the
//! request timeout.

use axum::extract::ConnectInfo;
use axum::routing::get;
use axum::Router;
use clasp_relay::http_serve::{serve, Timeouts};
use std::net::SocketAddr;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const SHORT: Timeouts = Timeouts {
    header_read: Duration::from_millis(300),
    request: Duration::from_millis(300),
};

async fn start() -> SocketAddr {
    let app = Router::new()
        .route(
            "/slow",
            get(|| async {
                tokio::time::sleep(Duration::from_secs(5)).await;
                "late"
            }),
        )
        .route(
            "/peer",
            get(|ConnectInfo(peer): ConnectInfo<SocketAddr>| async move { peer.to_string() }),
        )
        .route("/big", get(|| async { "x".repeat(4 << 20) }));
    serve("test", "127.0.0.1:0".parse().unwrap(), app, SHORT)
        .await
        .unwrap()
}

/// Read until the server closes, or panic after `limit`.
async fn read_until_closed(stream: &mut TcpStream, limit: Duration) -> String {
    let mut reply = Vec::new();
    tokio::time::timeout(limit, stream.read_to_end(&mut reply))
        .await
        .expect("the server kept the connection open")
        .ok();
    String::from_utf8_lossy(&reply).into_owned()
}

#[tokio::test]
async fn a_slow_request_gets_408() {
    let addr = start().await;
    let mut stream = TcpStream::connect(addr).await.unwrap();
    stream
        .write_all(b"GET /slow HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    let started = Instant::now();
    let reply = read_until_closed(&mut stream, Duration::from_secs(3)).await;
    assert!(reply.starts_with("HTTP/1.1 408"), "{reply}");
    assert!(started.elapsed() < Duration::from_secs(3));
}

#[tokio::test]
async fn headers_that_never_finish_are_cut_off() {
    let addr = start().await;
    let mut stream = TcpStream::connect(addr).await.unwrap();
    stream
        .write_all(b"GET /peer HTTP/1.1\r\nHost: x\r\n")
        .await
        .unwrap();
    let reply = read_until_closed(&mut stream, Duration::from_secs(3)).await;
    assert!(!reply.contains("200 OK"), "{reply}");
}

#[tokio::test]
async fn an_idle_connection_is_closed() {
    let addr = start().await;
    let mut stream = TcpStream::connect(addr).await.unwrap();
    read_until_closed(&mut stream, Duration::from_secs(3)).await;
}

#[tokio::test]
async fn a_connection_ends_after_its_request() {
    let addr = start().await;
    let mut stream = TcpStream::connect(addr).await.unwrap();
    // HTTP/1.1 keeps the connection alive by default; the server closes it.
    stream
        .write_all(b"GET /peer HTTP/1.1\r\nHost: x\r\n\r\n")
        .await
        .unwrap();
    let reply = read_until_closed(&mut stream, Duration::from_secs(3)).await;
    assert!(reply.starts_with("HTTP/1.1 200"), "{reply}");
}

#[tokio::test]
async fn handlers_see_the_client_address() {
    let addr = start().await;
    let mut stream = TcpStream::connect(addr).await.unwrap();
    let local = stream.local_addr().unwrap();
    stream
        .write_all(b"GET /peer HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    let reply = read_until_closed(&mut stream, Duration::from_secs(3)).await;
    assert!(reply.starts_with("HTTP/1.1 200"), "{reply}");
    assert!(reply.ends_with(&local.to_string()), "{reply}");
}

/// A client that asks for a large answer and never reads it cannot hold
/// the connection: the server gives up on the write.
#[tokio::test]
async fn a_client_that_never_reads_its_answer_is_dropped() {
    let addr = start().await;
    let socket = tokio::net::TcpSocket::new_v4().unwrap();
    socket.set_recv_buffer_size(4096).unwrap();
    let mut stream = socket.connect(addr).await.unwrap();
    stream
        .write_all(b"GET /big HTTP/1.1\r\nHost: x\r\n\r\n")
        .await
        .unwrap();
    tokio::time::sleep(SHORT.header_read + SHORT.request * 2 + Duration::from_secs(1)).await;
    let mut got = 0;
    let mut chunk = vec![0u8; 65536];
    loop {
        match tokio::time::timeout(Duration::from_secs(5), stream.read(&mut chunk)).await {
            Ok(Ok(0)) | Ok(Err(_)) => break,
            Ok(Ok(n)) => got += n,
            Err(_) => panic!("the server kept the connection open"),
        }
    }
    assert!(got < 4 << 20, "the server finished writing ({got} bytes)");
}
