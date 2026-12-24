//! The OSC bridge drops a packet whose bundles nest too deep. rosc's
//! decoder recursed once per level, and one datagram nested thousands deep
//! overflowed the stack and aborted the process.

use clasp_bridge::{Bridge, BridgeEvent, OscBridge, OscBridgeConfig};
use rosc::{OscMessage, OscPacket, OscType};
use std::time::Duration;

fn nested(depth: usize, addr: &str) -> Vec<u8> {
    let mut packet = rosc::encoder::encode(&OscPacket::Message(OscMessage {
        addr: addr.to_string(),
        args: vec![OscType::Int(1)],
    }))
    .unwrap();
    for _ in 0..depth {
        let mut bundle = b"#bundle\0".to_vec();
        bundle.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 1]);
        bundle.extend_from_slice(&(packet.len() as u32).to_be_bytes());
        bundle.extend_from_slice(&packet);
        packet = bundle;
    }
    packet
}

#[tokio::test]
async fn deeply_nested_bundles_are_dropped() {
    let port = std::net::UdpSocket::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let addr = format!("127.0.0.1:{port}");
    let mut bridge = OscBridge::new(OscBridgeConfig {
        bind_addr: addr.clone(),
        ..OscBridgeConfig::default()
    });
    let mut events = bridge.start().await.unwrap();
    let peer = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    // 400 deep fits the 9216-byte datagrams macOS allows.
    peer.send_to(&nested(400, "/deep"), &addr).await.unwrap();
    peer.send_to(&nested(1, "/shallow"), &addr).await.unwrap();

    let mut seen = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(1), async {
        while let Some(event) = events.recv().await {
            if let BridgeEvent::ToClasp(message) = event {
                seen.push(format!("{message:?}"));
            }
        }
    })
    .await;
    assert!(seen.iter().any(|m| m.contains("/shallow")), "{seen:?}");
    assert!(!seen.iter().any(|m| m.contains("/deep")), "{seen:?}");
    bridge.stop().await.unwrap();
}
