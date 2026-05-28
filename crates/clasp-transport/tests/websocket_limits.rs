//! Tests that the WebSocket transport enforces the configured message size
//! limit instead of silently dropping or accepting oversized frames.
//!
//! Regression context: the `max_message_size` field on `WebSocketConfig` used
//! to be defined but never wired into the protocol layer, so the documented
//! limit was not enforced and oversized payloads failed without a defined
//! error. These tests pin the wired behavior.

use bytes::Bytes;
use std::time::Duration;
use tokio::time::timeout;

use clasp_transport::{
    Transport, TransportEvent, TransportReceiver, TransportSender, TransportServer,
    WebSocketConfig, WebSocketServer, WebSocketTransport,
};

/// Bind a server with the given config and return its `ws://` URL plus the
/// bound server, ready for `accept()`.
async fn bind_server(config: WebSocketConfig) -> (String, WebSocketServer) {
    let server = WebSocketServer::bind("127.0.0.1:0")
        .await
        .expect("bind")
        .with_config(config);
    let addr = server.local_addr().expect("local_addr");
    (format!("ws://{}", addr), server)
}

#[tokio::test]
async fn small_message_under_limit_is_delivered() {
    let config = WebSocketConfig {
        max_message_size: 1024,
        max_frame_size: 1024,
        ..Default::default()
    };
    let (url, mut server) = bind_server(config).await;

    let accept = tokio::spawn(async move {
        let (_sender, mut receiver, _addr) = server.accept().await.expect("accept");
        loop {
            match receiver.recv().await {
                Some(TransportEvent::Data(data)) => return Some(data.len()),
                Some(TransportEvent::Connected) => continue,
                Some(TransportEvent::Disconnected { .. }) | None => return None,
                _ => continue,
            }
        }
    });

    let (sender, _receiver) = WebSocketTransport::connect(&url).await.expect("connect");
    sender
        .send(Bytes::from(vec![7u8; 256]))
        .await
        .expect("send");

    let received = timeout(Duration::from_secs(5), accept)
        .await
        .expect("accept timeout")
        .expect("join");
    assert_eq!(received, Some(256), "small message should be delivered");
}

#[tokio::test]
async fn oversized_message_surfaces_an_error_not_silence() {
    let config = WebSocketConfig {
        max_message_size: 1024,
        max_frame_size: 1024,
        ..Default::default()
    };
    let (url, mut server) = bind_server(config).await;

    // The server reports either an Error (tungstenite capacity error) or a
    // Disconnected event for the oversized frame. The point of the test is
    // that the oversized payload does NOT arrive as Data and does NOT vanish
    // silently: the connection terminates with a signal.
    let accept = tokio::spawn(async move {
        let (_sender, mut receiver, _addr) = server.accept().await.expect("accept");
        loop {
            match receiver.recv().await {
                Some(TransportEvent::Data(_)) => return "data",
                Some(TransportEvent::Error(_)) => return "error",
                Some(TransportEvent::Disconnected { .. }) | None => return "disconnected",
                _ => continue,
            }
        }
    });

    let (sender, _receiver) = WebSocketTransport::connect(&url).await.expect("connect");
    // 8 KiB, well over the 1 KiB limit.
    let _ = sender.send(Bytes::from(vec![9u8; 8192])).await;

    let outcome = timeout(Duration::from_secs(5), accept)
        .await
        .expect("accept timeout")
        .expect("join");
    assert_ne!(
        outcome, "data",
        "oversized message must not be delivered as data"
    );
}
