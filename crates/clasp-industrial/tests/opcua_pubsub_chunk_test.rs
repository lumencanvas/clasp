//! The OPC UA PubSub gateway against a publisher whose data set and
//! metadata are too large for one datagram: both come in chunks, out of
//! order and with a piece sent twice, and are put back together.

#![cfg(feature = "opcua-pubsub")]

mod profiles_support;

use clasp_bridge::BridgeSpec;
use opcua_pubsub::{
    Body, BuiltinType, DataSetMessage, DataSetMetaData, DiscoveryResponse, FieldMetaData,
    NetworkMessage, PublisherId, StatusCode, Variant,
};
use profiles_support::{text, Seen};
use serde_json::json;
use std::net::UdpSocket;
use std::time::Duration;

const FIELDS: usize = 120;
/// A datagram's most bytes, as a publisher on a 576 byte path would send.
const MOST: usize = 500;

fn metadata() -> DataSetMetaData {
    DataSetMetaData {
        name: "Line".into(),
        fields: (0..FIELDS)
            .map(|i| FieldMetaData::scalar(&format!("Station{i:03}"), BuiltinType::String))
            .collect(),
        ..DataSetMetaData::default()
    }
}

/// Chunks of one message, last first, the middle one twice.
fn chunked(message: NetworkMessage) -> Vec<Vec<u8>> {
    let mut chunks: Vec<Vec<u8>> = message
        .split(MOST)
        .unwrap()
        .iter()
        .map(|c| c.encode().unwrap())
        .collect();
    assert!(chunks.len() > 2, "{} chunks", chunks.len());
    chunks.reverse();
    let middle = chunks[chunks.len() / 2].clone();
    chunks.insert(1, middle);
    chunks
}

fn frame(n: u32) -> Vec<Vec<u8>> {
    let values = (0..FIELDS)
        .map(|i| Variant::String(format!("station {i} at {n}")))
        .collect();
    let mut set = DataSetMessage::key_frame(7, values);
    set.sequence = Some(n as u16);
    chunked(NetworkMessage::data(
        PublisherId::UInt16(4840),
        1,
        vec![set],
    ))
}

fn announcement() -> Vec<Vec<u8>> {
    chunked(NetworkMessage {
        body: Body::DiscoveryResponse(DiscoveryResponse::MetaData {
            sequence: 1,
            writer_id: 7,
            metadata: Box::new(metadata()),
            status: StatusCode::GOOD,
        }),
        group: None,
        payload_header: false,
        ..NetworkMessage::data(PublisherId::UInt16(4840), 1, vec![])
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn chunked_data_and_metadata_are_put_back_together() {
    let port = UdpSocket::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let mut gateway = clasp_industrial::create_bridge(BridgeSpec {
        id: "test".into(),
        protocol: "opcua-pubsub".into(),
        addr: format!("opc.udp://127.0.0.1:{port}"),
        options: Some(json!({"namespace": "/ps"})),
        ..Default::default()
    })
    .unwrap();
    let mut seen = Seen::new(gateway.start().await.unwrap(), "/ps");
    let (stop, stopped) = std::sync::mpsc::channel::<()>();
    std::thread::spawn(move || {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        socket
            .set_read_timeout(Some(Duration::from_millis(100)))
            .unwrap();
        let mut buf = [0u8; 2048];
        // The first request is lost, as a datagram can be: the gateway
        // asks again before naming fields by number.
        let mut lost = false;
        for n in 0u32.. {
            if stopped.try_recv().is_ok() {
                return;
            }
            for d in frame(n) {
                let _ = socket.send_to(&d, ("127.0.0.1", port));
            }
            if let Ok((len, from)) = socket.recv_from(&mut buf) {
                if let Ok(m) = NetworkMessage::decode(&buf[..len]) {
                    if matches!(m.body, Body::DiscoveryRequest(_))
                        && !std::mem::replace(&mut lost, true)
                    {
                        continue;
                    }
                    if matches!(m.body, Body::DiscoveryRequest(_)) {
                        for d in announcement() {
                            let _ = socket.send_to(&d, from);
                        }
                    }
                }
            }
        }
    });
    seen.until("named fields", |s| {
        s.get("/ps/4840/Line/Station119").is_some()
    })
    .await;
    let last = seen.get("/ps/4840/Line/Station119").cloned();
    assert!(
        matches!(&last, Some(clasp_core::Value::String(v)) if v.starts_with("station 119 at ")),
        "{last:?}"
    );
    assert!(
        !seen.values.keys().any(|a| a.contains("field")),
        "fields were put by number: the metadata did not come whole"
    );
    seen.until("status", |s| s.status("messages").is_some())
        .await;
    assert_eq!(seen.status("undecodable"), Some(clasp_core::Value::Int(0)));
    assert_eq!(seen.status("unsupported"), Some(clasp_core::Value::Int(0)));
    assert_eq!(seen.status("state"), Some(text("up")));
    stop.send(()).unwrap();
    gateway.stop().await.unwrap();
}
