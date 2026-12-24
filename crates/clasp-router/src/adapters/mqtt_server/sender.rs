//! The transport an MQTT client's CLASP session writes to: SETs and
//! PUBLISHes with a value or payload become MQTT PUBLISH packets on the
//! connection's outgoing channel, and everything else is dropped.
//!
//! The router encodes a message once and hands the same frame to every
//! subscriber, so a fan-out calls this with the same `Bytes` many times in a
//! row on one thread. The packet built for the last frame is kept per thread
//! and reused while the frame (same buffer, kept alive by the cache) and the
//! namespace are the same: a fan-out to N MQTT clients decodes and encodes
//! once, not N times.

use std::cell::RefCell;
use std::sync::Arc;

use bytes::{Bytes, BytesMut};
use clasp_core::{codec, Message};
use mqttbytes::v4::Publish;
use mqttbytes::QoS;
use tokio::sync::mpsc;

use super::topics::clasp_address_to_mqtt_topic;
use super::value_to_mqtt_payload;

/// Transport sender implementation for MQTT clients
pub(super) struct MqttTransportSender {
    tx: mpsc::Sender<Bytes>,
    namespace: Arc<str>,
}

impl MqttTransportSender {
    pub(super) fn new(tx: mpsc::Sender<Bytes>, namespace: Arc<str>) -> Self {
        Self { tx, namespace }
    }

    fn packet(&self, frame: &Bytes) -> Option<Bytes> {
        packet_for(frame, &self.namespace)
    }
}

#[async_trait::async_trait]
impl clasp_transport::TransportSender for MqttTransportSender {
    async fn send(&self, data: Bytes) -> std::result::Result<(), clasp_transport::TransportError> {
        if let Some(packet) = self.packet(&data) {
            self.tx
                .send(packet)
                .await
                .map_err(|e| clasp_transport::TransportError::SendFailed(e.to_string()))?;
        }
        Ok(())
    }

    fn try_send(&self, data: Bytes) -> std::result::Result<(), clasp_transport::TransportError> {
        if let Some(packet) = self.packet(&data) {
            self.tx
                .try_send(packet)
                .map_err(|e| clasp_transport::TransportError::SendFailed(e.to_string()))?;
        }
        Ok(())
    }

    fn is_connected(&self) -> bool {
        !self.tx.is_closed()
    }

    async fn close(&self) -> std::result::Result<(), clasp_transport::TransportError> {
        // Channel will be closed when dropped
        Ok(())
    }
}

struct Last {
    frame: Bytes,
    namespace: Arc<str>,
    packet: Option<Bytes>,
}

thread_local! {
    static LAST: RefCell<Option<Last>> = const { RefCell::new(None) };
}

/// The MQTT packet for the CLASP `frame`, from the per-thread cache when the
/// frame is the one seen last. Holding the frame keeps its buffer alive, so
/// a matching pointer and length is the same bytes.
fn packet_for(frame: &Bytes, namespace: &Arc<str>) -> Option<Bytes> {
    LAST.with(|last| {
        let mut last = last.borrow_mut();
        if let Some(hit) = last.as_ref() {
            if hit.frame.as_ptr() == frame.as_ptr()
                && hit.frame.len() == frame.len()
                // By value: each connection holds its own Arc of the name.
                && *hit.namespace == **namespace
            {
                return hit.packet.clone();
            }
        }
        let packet = codec::decode(frame)
            .ok()
            .and_then(|(msg, _)| clasp_to_mqtt_publish(&msg, namespace));
        *last = Some(Last {
            frame: frame.clone(),
            namespace: Arc::clone(namespace),
            packet: packet.clone(),
        });
        packet
    })
}

/// Convert a CLASP message to MQTT PUBLISH packet bytes. A SET carries its
/// value; a PUBLISH its value or, for events from CLASP clients, its
/// payload. Snapshots and everything else have no MQTT form here.
fn clasp_to_mqtt_publish(msg: &Message, namespace: &str) -> Option<Bytes> {
    let (address, value) = match msg {
        Message::Set(set) => (&set.address, &set.value),
        Message::Publish(publish) => (
            &publish.address,
            publish.value.as_ref().or(publish.payload.as_ref())?,
        ),
        _ => return None,
    };

    let topic = clasp_address_to_mqtt_topic(namespace, address);
    let payload = value_to_mqtt_payload(value);

    let publish = Publish::new(topic, QoS::AtMostOnce, payload);
    let mut buf = BytesMut::new();
    publish.write(&mut buf).ok()?;
    Some(buf.freeze())
}

#[cfg(test)]
#[path = "sender_tests.rs"]
mod tests;
