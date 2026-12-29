//! A router's stop ends its MQTT connections and OSC sessions, as it does
//! its WebSocket ones, so a graceful shutdown does not wait out its whole
//! drain timeout on sessions nothing would close.

use crate::adapters::{MqttServerConfig, OscServerConfig};
use crate::{MultiProtocolConfig, Router};
use bytes::BytesMut;
use rosc::{OscMessage, OscPacket, OscType};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpStream, UdpSocket};

async fn free_tcp() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    listener.local_addr().unwrap().to_string()
}

async fn free_udp() -> String {
    let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    socket.local_addr().unwrap().to_string()
}

async fn mqtt_client(addr: &str) -> TcpStream {
    let mut stream = None;
    for _ in 0..100 {
        if let Ok(s) = TcpStream::connect(addr).await {
            stream = Some(s);
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let mut stream = stream.expect("MQTT listening");
    let mut buf = BytesMut::new();
    mqttbytes::v4::Connect::new("stopping")
        .write(&mut buf)
        .unwrap();
    stream.write_all(&buf).await.unwrap();
    let mut ack = [0u8; 4];
    stream.read_exact(&mut ack).await.unwrap();
    assert_eq!(ack, [0x20, 2, 0, 0], "a CONNACK that accepts");
    stream
}

#[tokio::test]
async fn stopping_the_router_ends_mqtt_connections_and_osc_sessions() {
    let router = Arc::new(Router::default());
    let (mqtt, osc) = (free_tcp().await, free_udp().await);
    let config = MultiProtocolConfig {
        mqtt: Some(MqttServerConfig {
            bind_addr: mqtt.clone(),
            ..MqttServerConfig::default()
        }),
        osc: Some(OscServerConfig {
            bind_addr: osc.clone(),
            ..OscServerConfig::default()
        }),
        ..MultiProtocolConfig::default()
    };
    let serving = Arc::clone(&router);
    let handle = tokio::spawn(async move { serving.serve_all(config).await });

    let mut client = mqtt_client(&mqtt).await;
    let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let packet = rosc::encoder::encode(&OscPacket::Message(OscMessage {
        addr: "/fader/1".into(),
        args: vec![OscType::Float(0.5)],
    }))
    .unwrap();
    for _ in 0..100 {
        if router.session_count() == 2 {
            break;
        }
        peer.send_to(&packet, &osc).await.unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(router.session_count(), 2, "an MQTT and an OSC session");

    router.stop();
    let started = tokio::time::Instant::now();
    while router.session_count() > 0 && started.elapsed() < Duration::from_secs(2) {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        router.session_count(),
        0,
        "every session ends with the router"
    );
    let read = tokio::time::timeout(Duration::from_secs(2), client.read(&mut [0u8; 16])).await;
    assert!(
        matches!(read, Ok(Ok(0)) | Ok(Err(_))),
        "the MQTT connection is closed"
    );
    tokio::time::timeout(Duration::from_secs(2), handle)
        .await
        .expect("serve_all returns once the router stops")
        .unwrap()
        .unwrap();
}
