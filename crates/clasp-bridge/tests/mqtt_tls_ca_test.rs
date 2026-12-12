//! MQTT over TLS with a private CA, against the router's own TLS MQTT
//! listener. The binaries that carry the bridge link two rustls crypto
//! providers (aws-lc-rs through rumqttc, ring through the HTTP client), and
//! with two linked and none chosen rustls panics when it builds a config.

#![cfg(feature = "mqtt")]

use clasp_bridge::mqtt::{MqttBridge, MqttBridgeConfig};
use clasp_bridge::{Bridge, BridgeEvent};
use clasp_router::adapters::{MqttServerConfig, TlsConfig};
use clasp_router::{MultiProtocolConfig, Router};
use std::time::Duration;
use tokio::net::TcpStream;

/// A TLS MQTT listener on a free port; returns the port and the CA (the
/// self-signed certificate) as PEM.
async fn tls_broker(dir: &std::path::Path) -> (u16, Vec<u8>) {
    let generated = rcgen::generate_simple_self_signed(vec!["localhost".to_string()]).unwrap();
    let cert_path = dir.join("cert.pem");
    let key_path = dir.join("key.pem");
    std::fs::write(&cert_path, generated.cert.pem()).unwrap();
    std::fs::write(&key_path, generated.key_pair.serialize_pem()).unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let config = MultiProtocolConfig {
        mqtt: Some(MqttServerConfig {
            bind_addr: format!("127.0.0.1:{port}"),
            tls: Some(TlsConfig {
                cert_path: cert_path.to_string_lossy().into_owned(),
                key_path: key_path.to_string_lossy().into_owned(),
            }),
            ..Default::default()
        }),
        ..Default::default()
    };
    tokio::spawn(async move { Router::default().serve_all(config).await });
    for _ in 0..50 {
        if TcpStream::connect(("127.0.0.1", port)).await.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    (port, generated.cert.pem().into_bytes())
}

#[tokio::test]
async fn the_bridge_connects_to_a_tls_broker_it_trusts_by_ca() {
    let dir = std::env::temp_dir().join(format!("bridge-mqtts-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (port, ca) = tls_broker(&dir).await;

    let config = MqttBridgeConfig {
        broker_host: "localhost".to_string(),
        broker_port: port,
        ..Default::default()
    };
    let mut bridge = MqttBridge::new(config).with_tls_ca(ca);
    let mut rx = bridge.start().await.expect("start");
    let connected = tokio::time::timeout(Duration::from_secs(10), async {
        while let Some(event) = rx.recv().await {
            if matches!(event, BridgeEvent::Connected) {
                return true;
            }
        }
        false
    })
    .await;
    let _ = bridge.stop().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(connected, Ok(true), "no Connected event over TLS");
}
