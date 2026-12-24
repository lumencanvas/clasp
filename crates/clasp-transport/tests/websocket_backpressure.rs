//! A peer that stops reading: the server's queue for it is bounded in
//! bytes for every class of message, a reliable message that does not fit
//! closes the connection, and a write that makes no progress times out.

use bytes::Bytes;
use std::time::Duration;
use tokio::time::timeout;

use clasp_transport::{
    DropPolicy, TransportEvent, TransportReceiver, TransportSender, TransportServer,
    WebSocketConfig, WebSocketServer,
};

const CHUNK: usize = 60 * 1024;

/// A server with `config`, and a client that completes the WebSocket
/// handshake and then never reads, so the server's writes back up.
async fn stalled_peer(
    config: WebSocketConfig,
) -> (
    impl TransportSender,
    impl TransportReceiver,
    impl Send, // the client, kept alive
) {
    let mut server = WebSocketServer::bind("127.0.0.1:0")
        .await
        .unwrap()
        .with_config(config);
    let url = format!("ws://{}", server.local_addr().unwrap());
    let accept = tokio::spawn(async move { server.accept().await.map(|(s, r, _)| (s, r)) });
    let (client, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    let (sender, receiver) = accept.await.unwrap().unwrap();
    (sender, receiver, client)
}

async fn disconnected(receiver: &mut impl TransportReceiver) -> bool {
    timeout(Duration::from_secs(5), async {
        loop {
            match receiver.recv().await {
                Some(TransportEvent::Disconnected { .. }) | None => return true,
                Some(_) => continue,
            }
        }
    })
    .await
    .unwrap_or(false)
}

#[tokio::test]
async fn reliable_messages_past_the_byte_limit_close_the_connection() {
    let config = WebSocketConfig {
        max_reliable_bytes: 512 * 1024,
        ..Default::default()
    };
    let (sender, mut receiver, _client) = stalled_peer(config).await;

    // 32 MB if nothing stopped it; the kernel buffers take a few MB.
    let mut refused = None;
    for i in 0..512 {
        if sender.send(Bytes::from(vec![1u8; CHUNK])).await.is_err() {
            refused = Some(i);
            break;
        }
    }
    assert!(
        refused.is_some(),
        "512 reliable sends of {CHUNK} bytes to a peer that does not read were all queued"
    );
    assert!(!sender.is_connected());
    assert!(
        disconnected(&mut receiver).await,
        "the connection stayed open"
    );
}

#[tokio::test]
async fn droppable_messages_are_bounded_in_bytes() {
    let config = WebSocketConfig {
        max_queued_bytes: 256 * 1024,
        ..Default::default()
    };
    let (sender, _receiver, _client) = stalled_peer(config).await;
    let mut rejected = 0;
    for _ in 0..512 {
        let outcome = sender
            .try_send_classified(Bytes::from(vec![2u8; CHUNK]), DropPolicy::DropNewest, None)
            .unwrap();
        if outcome == clasp_transport::PushOutcome::Rejected {
            rejected += 1;
        }
    }
    // The queue holds at most 256 KB; the rest of the 30 MB is refused
    // once the kernel buffers are full.
    assert!(rejected > 400, "only {rejected} of 512 were refused");
}

#[tokio::test]
async fn a_write_that_makes_no_progress_times_out() {
    let config = WebSocketConfig {
        write_timeout: Duration::from_millis(500),
        ..Default::default()
    };
    let (sender, mut receiver, _client) = stalled_peer(config).await;
    // Enough to fill the socket buffers, which the queue then waits on.
    for _ in 0..256 {
        let _ =
            sender.try_send_classified(Bytes::from(vec![3u8; CHUNK]), DropPolicy::DropOldest, None);
        tokio::task::yield_now().await;
    }
    assert!(
        disconnected(&mut receiver).await,
        "a writer stuck on a peer that does not read was never closed"
    );
    assert!(!sender.is_connected());
}

#[test]
fn the_default_message_limit_is_one_clasp_frame() {
    let config = WebSocketConfig::default();
    // A 65535-byte payload and a 12-byte header with timestamp.
    assert_eq!(config.max_message_size, 65_547);
    assert_eq!(config.max_frame_size, 65_547);
}
