//! MQTT and OSC adapters on a router, and an MQTT client to talk to them.

#![allow(dead_code)]

use std::net::UdpSocket as StdUdpSocket;
use std::sync::Arc;
use std::time::Duration;

use bytes::BytesMut;
use clasp_router::adapters::{MqttServerConfig, OscServerConfig};
use clasp_router::{MultiProtocolConfig, Router};
use mqttbytes::v4::{Connect, Packet, Publish, Subscribe, SubscribeReasonCode};
use mqttbytes::QoS;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

pub const DEADLINE: Duration = Duration::from_secs(5);

/// The MQTT and OSC ports of one pod's adapters.
pub struct Adapters {
    pub mqtt: String,
    pub osc: String,
}

pub async fn free_tcp_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    listener.local_addr().unwrap().port()
}

pub fn free_udp_port() -> u16 {
    StdUdpSocket::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// Serve the MQTT and OSC adapters of `router` (OSC peers auto-subscribe to
/// their namespace).
pub async fn start_adapters(router: &Arc<Router>) -> Adapters {
    let adapters = Adapters {
        mqtt: format!("127.0.0.1:{}", free_tcp_port().await),
        osc: format!("127.0.0.1:{}", free_udp_port()),
    };
    let config = MultiProtocolConfig {
        mqtt: Some(MqttServerConfig {
            bind_addr: adapters.mqtt.clone(),
            ..Default::default()
        }),
        osc: Some(OscServerConfig {
            bind_addr: adapters.osc.clone(),
            auto_subscribe: true,
            ..Default::default()
        }),
        ..Default::default()
    };
    let router = Arc::clone(router);
    tokio::spawn(async move {
        let _ = router.serve_all(config).await;
    });
    adapters
}

pub async fn next_packet(stream: &mut TcpStream, read: &mut BytesMut) -> Option<Packet> {
    loop {
        match mqttbytes::v4::read(read, 65535) {
            Ok(packet) => return Some(packet),
            Err(mqttbytes::Error::InsufficientBytes(_)) => {}
            Err(e) => panic!("parse error: {e}"),
        }
        let n = tokio::time::timeout(DEADLINE, stream.read_buf(read))
            .await
            .ok()?
            .ok()?;
        if n == 0 {
            return None;
        }
    }
}

pub async fn send(stream: &mut TcpStream, write: impl FnOnce(&mut BytesMut)) {
    let mut buf = BytesMut::new();
    write(&mut buf);
    stream.write_all(&buf).await.unwrap();
}

pub async fn mqtt_connect(addr: &str, client_id: &str) -> (TcpStream, BytesMut) {
    let mut stream = None;
    for _ in 0..200 {
        if let Ok(s) = TcpStream::connect(addr).await {
            stream = Some(s);
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let mut stream = stream.expect("MQTT adapter listening");
    send(&mut stream, |buf| {
        Connect::new(client_id).write(buf).unwrap();
    })
    .await;
    let mut read = BytesMut::new();
    match next_packet(&mut stream, &mut read).await {
        Some(Packet::ConnAck(_)) => {}
        other => panic!("expected CONNACK, got {other:?}"),
    }
    (stream, read)
}

pub async fn mqtt_subscribe(stream: &mut TcpStream, read: &mut BytesMut, filter: &str) {
    send(stream, |buf| {
        let mut sub = Subscribe::new(filter, QoS::AtMostOnce);
        sub.pkid = 1;
        sub.write(buf).unwrap();
    })
    .await;
    loop {
        match next_packet(stream, read).await {
            Some(Packet::SubAck(ack)) => {
                assert!(matches!(
                    ack.return_codes[0],
                    SubscribeReasonCode::Success(_)
                ));
                return;
            }
            Some(_) => continue,
            None => panic!("connection closed before SUBACK"),
        }
    }
}

pub async fn mqtt_publish(stream: &mut TcpStream, read: &mut BytesMut, topic: &str, payload: &str) {
    send(stream, |buf| {
        let mut publish = Publish::new(topic, QoS::AtLeastOnce, payload.to_string());
        publish.pkid = 7;
        publish.write(buf).unwrap();
    })
    .await;
    loop {
        match next_packet(stream, read).await {
            Some(Packet::PubAck(ack)) if ack.pkid == 7 => return,
            Some(_) => continue,
            None => panic!("connection closed before PUBACK"),
        }
    }
}

/// The next PUBLISH the client receives, as (topic, payload).
pub async fn mqtt_received(
    stream: &mut TcpStream,
    read: &mut BytesMut,
) -> Option<(String, String)> {
    loop {
        match next_packet(stream, read).await? {
            Packet::Publish(p) => {
                return Some((p.topic, String::from_utf8_lossy(&p.payload).to_string()))
            }
            _ => continue,
        }
    }
}
