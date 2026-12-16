//! CLASP P2P WebRTC Example (Rust)
//!
//! Two peers find each other through the router, open a WebRTC DataChannel,
//! and send data directly. The router carries only the signaling.
//!
//! Usage (the same command in two terminals):
//!   cargo run -p clasp-examples --features p2p --example p2p_webrtc
//!
//! A peer announces itself when it connects. The peer that was already
//! running sees the announcement and connects to the newcomer.

use bytes::Bytes;
use clasp_client::{Clasp, P2PEvent, SendResult};
use clasp_core::P2PConfig;
use std::env;
use std::time::Duration;
use tokio::sync::mpsc;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    println!("=== CLASP P2P WebRTC Example (Rust) ===\n");

    let url = env::var("CLASP_URL").unwrap_or_else(|_| "ws://localhost:7330".to_string());

    let client = Clasp::builder(&url)
        .name("P2P Example")
        .p2p_config(P2PConfig::default())
        .connect()
        .await?;
    println!("Session: {}", client.session_id().unwrap_or_default());

    // P2P events arrive on the client's tasks; handle them here.
    let (tx, mut events) = mpsc::unbounded_channel();
    client.on_p2p_event(move |event| {
        let _ = tx.send(event);
    });

    println!("Waiting for a peer: run this example again in another terminal.\n");

    let deadline = tokio::time::sleep(Duration::from_secs(60));
    tokio::pin!(deadline);
    loop {
        let event = tokio::select! {
            _ = &mut deadline => {
                println!("Stopping after 60 s");
                break;
            }
            _ = tokio::signal::ctrl_c() => break,
            event = events.recv() => match event {
                Some(event) => event,
                None => break,
            },
        };
        match event {
            P2PEvent::PeerAnnounced { session_id, .. } => {
                println!("Peer announced: {session_id}, connecting");
                client.connect_to_peer(&session_id).await?;
            }
            P2PEvent::Connected { peer_session_id } => {
                println!("Connected to {peer_session_id}");
                let hello = Bytes::from("hello over a DataChannel");
                let how = client.send_p2p(&peer_session_id, hello, true).await?;
                let route = match how {
                    SendResult::P2P => "directly",
                    SendResult::Relay => "through the router",
                };
                println!("  sent a hello {route}");
                for i in 0..5 {
                    let sample = Bytes::from(format!("sample {i}"));
                    client.send_p2p(&peer_session_id, sample, false).await?;
                }
                println!("  sent 5 samples on the unreliable channel");
            }
            P2PEvent::Data {
                peer_session_id,
                data,
                reliable,
            } => {
                let channel = if reliable { "reliable" } else { "unreliable" };
                println!(
                    "From {peer_session_id} ({channel}): {}",
                    String::from_utf8_lossy(&data)
                );
            }
            P2PEvent::ConnectionFailed {
                peer_session_id,
                reason,
            } => println!("No P2P link to {peer_session_id}: {reason}"),
            P2PEvent::Disconnected {
                peer_session_id, ..
            } => println!("{peer_session_id} disconnected"),
        }
    }

    client.close().await;
    Ok(())
}
