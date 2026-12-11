//! The transport an MQTT client's CLASP session writes to: SETs and
//! PUBLISHes with a value become MQTT PUBLISH packets on the connection's
//! outgoing channel, and everything else is dropped.

use bytes::{Bytes, BytesMut};
use clasp_core::{codec, Message};
use mqttbytes::v4::Publish;
use mqttbytes::QoS;
use tokio::sync::mpsc;

use super::value_to_mqtt_payload;

/// Transport sender implementation for MQTT clients
pub(super) struct MqttTransportSender {
    tx: mpsc::Sender<Bytes>,
}

impl MqttTransportSender {
    pub(super) fn new(tx: mpsc::Sender<Bytes>) -> Self {
        Self { tx }
    }
}

#[async_trait::async_trait]
impl clasp_transport::TransportSender for MqttTransportSender {
    async fn send(&self, data: Bytes) -> std::result::Result<(), clasp_transport::TransportError> {
        // MQTT clients receive CLASP messages as MQTT PUBLISH packets
        // We need to convert the CLASP message to MQTT format
        // For now, this is a placeholder - actual implementation would parse
        // the CLASP message and convert to MQTT PUBLISH

        // Decode CLASP message
        if let Ok((msg, _)) = codec::decode(&data) {
            if let Some(mqtt_data) = clasp_to_mqtt_publish(&msg) {
                self.tx
                    .send(mqtt_data)
                    .await
                    .map_err(|e| clasp_transport::TransportError::SendFailed(e.to_string()))?;
            }
        }
        Ok(())
    }

    fn try_send(&self, data: Bytes) -> std::result::Result<(), clasp_transport::TransportError> {
        if let Ok((msg, _)) = codec::decode(&data) {
            if let Some(mqtt_data) = clasp_to_mqtt_publish(&msg) {
                self.tx
                    .try_send(mqtt_data)
                    .map_err(|e| clasp_transport::TransportError::SendFailed(e.to_string()))?;
            }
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

/// Convert CLASP message to MQTT PUBLISH packet bytes
fn clasp_to_mqtt_publish(msg: &Message) -> Option<Bytes> {
    let (address, value) = match msg {
        Message::Set(set) => (&set.address, &set.value),
        Message::Publish(pub_msg) => {
            if let Some(val) = &pub_msg.value {
                (&pub_msg.address, val)
            } else {
                return None;
            }
        }
        Message::Snapshot(_) => {
            // For snapshots, we'd need to send multiple PUBLISH packets
            // This is handled separately
            return None;
        }
        _ => return None,
    };

    // Strip /mqtt prefix to get MQTT topic
    let topic = address
        .strip_prefix("/mqtt/")
        .unwrap_or(address.trim_start_matches('/'));
    let payload = value_to_mqtt_payload(value);

    let publish = Publish::new(topic, QoS::AtMostOnce, payload);
    let mut buf = BytesMut::new();
    if publish.write(&mut buf).is_ok() {
        Some(buf.freeze())
    } else {
        None
    }
}
