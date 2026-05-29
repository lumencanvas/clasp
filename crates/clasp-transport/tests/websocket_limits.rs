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
    DropPolicy, PushOutcome, Transport, TransportEvent, TransportReceiver, TransportSender,
    TransportServer, WebSocketConfig, WebSocketServer, WebSocketTransport,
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
async fn burst_of_messages_all_delivered_in_order() {
    // Exercises the batched write-drain path: many frames queued between wakes
    // must all be flushed and arrive, in order.
    let (url, mut server) = bind_server(WebSocketConfig::default()).await;
    const N: usize = 500;

    let accept = tokio::spawn(async move {
        let (_sender, mut receiver, _addr) = server.accept().await.expect("accept");
        let mut seq = Vec::with_capacity(N);
        while seq.len() < N {
            match receiver.recv().await {
                Some(TransportEvent::Data(data)) => {
                    // First 4 bytes are a big-endian index.
                    let idx = u32::from_be_bytes([data[0], data[1], data[2], data[3]]);
                    seq.push(idx);
                }
                Some(TransportEvent::Connected) => continue,
                Some(TransportEvent::Disconnected { .. }) | None => break,
                _ => continue,
            }
        }
        seq
    });

    let (sender, _receiver) = WebSocketTransport::connect(&url).await.expect("connect");
    for i in 0..N as u32 {
        let mut payload = i.to_be_bytes().to_vec();
        payload.extend_from_slice(&[0u8; 60]);
        sender.send(Bytes::from(payload)).await.expect("send");
    }

    let seq = timeout(Duration::from_secs(10), accept)
        .await
        .expect("accept timeout")
        .expect("join");
    assert_eq!(seq.len(), N, "all messages should be delivered");
    let in_order: Vec<u32> = (0..N as u32).collect();
    assert_eq!(seq, in_order, "messages should arrive in order");
}

#[tokio::test]
async fn classified_send_delivers_in_order() {
    // The policy-aware send path (try_send_classified) must enqueue and deliver
    // like the plain path when there is headroom. This pins the wiring of the
    // OutboundQueue into the transport; the drop/coalesce policies themselves are
    // unit-tested on OutboundQueue (they cannot be forced reliably over a
    // loopback socket, which drains too fast to fill the queue).
    let (url, mut server) = bind_server(WebSocketConfig::default()).await;
    const N: usize = 50;

    let accept = tokio::spawn(async move {
        let (_sender, mut receiver, _addr) = server.accept().await.expect("accept");
        let mut seq = Vec::with_capacity(N);
        while seq.len() < N {
            match receiver.recv().await {
                Some(TransportEvent::Data(data)) => {
                    seq.push(u32::from_be_bytes([data[0], data[1], data[2], data[3]]));
                }
                Some(TransportEvent::Connected) => continue,
                Some(TransportEvent::Disconnected { .. }) | None => break,
                _ => continue,
            }
        }
        seq
    });

    let (sender, _receiver) = WebSocketTransport::connect(&url).await.expect("connect");
    for i in 0..N as u32 {
        let mut payload = i.to_be_bytes().to_vec();
        payload.extend_from_slice(&[0u8; 12]);
        let outcome = sender
            .try_send_classified(Bytes::from(payload), DropPolicy::DropOldest, None)
            .expect("classified send");
        // With buffer headroom every message is queued, nothing dropped.
        assert_eq!(outcome, PushOutcome::Queued);
    }

    let seq = timeout(Duration::from_secs(10), accept)
        .await
        .expect("accept timeout")
        .expect("join");
    assert_eq!(
        seq,
        (0..N as u32).collect::<Vec<_>>(),
        "classified sends arrive in order"
    );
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
