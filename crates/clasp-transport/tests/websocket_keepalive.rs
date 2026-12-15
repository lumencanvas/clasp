//! The WebSocket keepalive: `send_keepalive` sends a WebSocket ping, and
//! `last_received` moves when the peer's stack answers it. The router's idle
//! sweep relies on this to keep clients that ignore the CLASP PING (Rust
//! clasp-client 4.5 and earlier, the WASM client), since every WebSocket
//! stack that reads its socket answers a ping by itself.

use std::time::{Duration, Instant};

use clasp_transport::{
    Transport, TransportReceiver, TransportSender, TransportServer, WebSocketServer,
    WebSocketTransport,
};

async fn bind_server() -> (String, WebSocketServer) {
    let server = WebSocketServer::bind("127.0.0.1:0").await.expect("bind");
    let addr = server.local_addr().expect("local_addr");
    (format!("ws://{}", addr), server)
}

async fn received_after(sender: &dyn TransportSender, since: Instant) -> bool {
    for _ in 0..100 {
        if sender.last_received().expect("tracked") > since {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    false
}

/// A client that reads its socket answers the ping, and the server sees it.
#[tokio::test]
async fn a_reading_client_answers_the_keepalive() {
    let (url, mut server) = bind_server().await;
    let accept = tokio::spawn(async move { server.accept().await.expect("accept") });
    let (_client, _client_rx) = WebSocketTransport::connect(&url).await.expect("connect");
    let (sender, mut receiver, _addr) = accept.await.expect("join");
    // A server connection reads its socket when its receiver is polled, as
    // the router's session loop always does.
    tokio::spawn(async move { while receiver.recv().await.is_some() {} });

    tokio::time::sleep(Duration::from_millis(50)).await;
    let before = Instant::now();
    assert!(!received_after(&sender, before).await, "nothing sent yet");

    assert!(sender.send_keepalive());
    assert!(
        received_after(&sender, before).await,
        "the client's pong must move last_received"
    );
}

/// A peer that never reads its socket, like one on a dead link, does not
/// answer, so last_received stays where it was.
#[tokio::test]
async fn a_silent_peer_does_not_answer_the_keepalive() {
    let (url, mut server) = bind_server().await;
    let accept = tokio::spawn(async move { server.accept().await.expect("accept") });
    // Complete the handshake, then never poll the stream again.
    let (_stream, _response) = tokio_tungstenite::connect_async(url.as_str())
        .await
        .expect("connect");
    let (sender, mut receiver, _addr) = accept.await.expect("join");
    tokio::spawn(async move { while receiver.recv().await.is_some() {} });

    tokio::time::sleep(Duration::from_millis(50)).await;
    let before = Instant::now();
    assert!(sender.send_keepalive());
    assert!(
        !received_after(&sender, before).await,
        "a peer that does not read cannot have answered"
    );
}

/// A closed sender has no keepalive to send.
#[tokio::test]
async fn a_closed_sender_sends_no_keepalive() {
    let (url, mut server) = bind_server().await;
    let accept = tokio::spawn(async move { server.accept().await.expect("accept") });
    let (_client, _client_rx) = WebSocketTransport::connect(&url).await.expect("connect");
    let (sender, _receiver, _addr) = accept.await.expect("join");
    sender.close().await.expect("close");
    assert!(!sender.send_keepalive());
}
