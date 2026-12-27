//! A stopped UDP bridge gives its port back at once, so a host can start
//! it again on the same port without waiting for a packet to arrive.

#![cfg(all(feature = "osc", feature = "artnet"))]

use clasp_bridge::{ArtNetBridge, ArtNetBridgeConfig, Bridge, OscBridge, OscBridgeConfig};

fn free_port() -> String {
    let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    socket.local_addr().unwrap().to_string()
}

#[tokio::test]
async fn a_stopped_osc_bridge_frees_its_port() {
    let addr = free_port();
    for _ in 0..3 {
        let mut bridge = OscBridge::new(OscBridgeConfig {
            bind_addr: addr.clone(),
            remote_addr: None,
            namespace: "/osc".into(),
        });
        let _events = bridge.start().await.expect("the port is free");
        bridge.stop().await.unwrap();
    }
    std::net::UdpSocket::bind(&addr).expect("free after stop");
}

#[tokio::test]
async fn a_stopped_artnet_bridge_frees_its_port() {
    let addr = free_port();
    for _ in 0..3 {
        let mut bridge = ArtNetBridge::new(ArtNetBridgeConfig {
            bind_addr: addr.clone(),
            remote_addr: None,
            universes: vec![0],
            namespace: "/artnet".into(),
        });
        let _events = bridge.start().await.expect("the port is free");
        bridge.stop().await.unwrap();
    }
    std::net::UdpSocket::bind(&addr).expect("free after stop");
}
