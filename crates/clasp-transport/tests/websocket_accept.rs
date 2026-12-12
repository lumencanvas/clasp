//! The WebSocket server's accept path: a connection that is slow or silent
//! in its handshake must not hold up anyone else's, every handshake has a
//! deadline, and handshakes beyond the cap wait for a slot. (How many
//! simultaneous connects a server takes depends on the kernel's listen
//! backlog cap, `somaxconn`, and is measured by the load rig, not here.)

use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::timeout;

use clasp_transport::{
    Transport, TransportServer, WebSocketConfig, WebSocketServer, WebSocketTransport,
};

async fn bind(config: WebSocketConfig) -> (String, std::net::SocketAddr, WebSocketServer) {
    let server = WebSocketServer::bind("127.0.0.1:0")
        .await
        .expect("bind")
        .with_config(config);
    let addr = server.local_addr().expect("local_addr");
    (format!("ws://{addr}"), addr, server)
}

/// Accept connections in the background and count them.
fn accept_all(mut server: WebSocketServer) -> tokio::sync::mpsc::UnboundedReceiver<()> {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok(conn) = server.accept().await {
            held.push(conn);
            if tx.send(()).is_err() {
                break;
            }
        }
    });
    rx
}

#[tokio::test]
async fn a_silent_connection_does_not_hold_up_the_next() {
    let (url, addr, server) = bind(WebSocketConfig::default()).await;
    let mut accepted = accept_all(server);

    // Connects and never sends a byte.
    let _silent = TcpStream::connect(addr).await.unwrap();
    // Sends half a request line and stops.
    let mut slow = TcpStream::connect(addr).await.unwrap();
    slow.write_all(b"GET / HTTP/1.1\r\nHost: x\r\n")
        .await
        .unwrap();

    let connect = timeout(Duration::from_secs(3), WebSocketTransport::connect(&url)).await;
    assert!(
        matches!(connect, Ok(Ok(_))),
        "a client behind a silent one could not connect"
    );
    timeout(Duration::from_secs(3), accepted.recv())
        .await
        .expect("the client was not accepted")
        .expect("accept loop ended");
}

#[tokio::test]
async fn a_handshake_that_does_not_finish_is_closed_at_its_deadline() {
    let config = WebSocketConfig {
        handshake_timeout: Duration::from_millis(300),
        ..Default::default()
    };
    let (_url, addr, server) = bind(config).await;
    let _accepted = accept_all(server);

    let mut slow = TcpStream::connect(addr).await.unwrap();
    slow.write_all(b"GET / HTTP/1.1\r\n").await.unwrap();
    let mut buf = [0u8; 64];
    let read = timeout(Duration::from_secs(3), slow.read(&mut buf))
        .await
        .expect("the server kept the half-open handshake past its deadline");
    assert!(
        matches!(read, Ok(0) | Err(_)),
        "expected a close, got {read:?}"
    );
}

#[tokio::test]
async fn handshakes_beyond_the_cap_wait_for_a_slot() {
    let config = WebSocketConfig {
        handshake_timeout: Duration::from_millis(400),
        max_pending_handshakes: 2,
        ..Default::default()
    };
    let (url, addr, server) = bind(config).await;
    let mut accepted = accept_all(server);

    // Two silent connections take both handshake slots until their deadline.
    let _a = TcpStream::connect(addr).await.unwrap();
    let _b = TcpStream::connect(addr).await.unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;

    let started = std::time::Instant::now();
    let client = timeout(Duration::from_secs(3), WebSocketTransport::connect(&url))
        .await
        .expect("the client never got a handshake slot");
    assert!(client.is_ok());
    timeout(Duration::from_secs(3), accepted.recv())
        .await
        .expect("not accepted")
        .unwrap();
    assert!(
        started.elapsed() >= Duration::from_millis(250),
        "the cap did not hold: connected after {:?}",
        started.elapsed()
    );
}
