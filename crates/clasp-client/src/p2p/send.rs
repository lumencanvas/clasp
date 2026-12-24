//! Sending data to a peer: over the P2P link when there is one, otherwise
//! through the router, as a signal to the peer's session.
//!
//! Through the router the data travels as a PUBLISH to the peer's signal
//! address, `{type: "data", from, data}` with the bytes as a binary value.
//! The router hands a signal only to the session it is addressed to, so
//! the data reaches that peer alone, in order.

use bytes::Bytes;
use clasp_core::{
    signal_address, Message, P2PConnectionState, PublishMessage, RoutingMode, SignalType, Value,
};
use std::collections::HashMap;
use tracing::warn;

use super::{P2PManager, SendResult};
use crate::error::{ClientError, Result};

/// The `type` of a signal that carries data.
const DATA: &str = "data";

impl P2PManager {
    /// Send data to a peer, automatically choosing P2P or relay
    ///
    /// Returns `SendResult::P2P` if sent via P2P, `SendResult::Relay` if sent via server relay,
    /// or an error if both failed.
    pub async fn send_to_peer(
        &self,
        peer_session_id: &str,
        data: Bytes,
        reliable: bool,
    ) -> Result<SendResult> {
        let routing_mode = self.routing_mode();

        // Check routing mode and fallback status
        let use_p2p = match routing_mode {
            RoutingMode::ServerOnly => false,
            RoutingMode::P2POnly => true,
            RoutingMode::PreferP2P => {
                // Use P2P unless peer is in fallback list
                !self.should_use_relay(peer_session_id)
            }
        };

        if use_p2p {
            // Try P2P first
            if let Some(connection) = self.connections.get(peer_session_id) {
                if connection.state == P2PConnectionState::Connected {
                    if let Some(ref transport) = connection.transport {
                        match if reliable {
                            transport.send_reliable(data.clone()).await
                        } else {
                            transport.send_unreliable(data.clone()).await
                        } {
                            Ok(()) => return Ok(SendResult::P2P),
                            Err(e) => {
                                // P2P send failed, fall back if allowed
                                warn!("P2P send to {} failed: {}", peer_session_id, e);
                                if self.config.auto_fallback && routing_mode != RoutingMode::P2POnly
                                {
                                    drop(connection);
                                    self.mark_p2p_failed(peer_session_id, &e.to_string());
                                    // Continue to relay fallback below
                                } else {
                                    return Err(ClientError::SendFailed(e.to_string()));
                                }
                            }
                        }
                    }
                }
            }

            // P2P not available, check if we should fall back
            if routing_mode == RoutingMode::P2POnly {
                return Err(ClientError::P2PNotConnected(peer_session_id.to_string()));
            }
        }

        self.send_relayed(peer_session_id, data).await?;
        Ok(SendResult::Relay)
    }

    /// Send `data` to a peer through the router.
    async fn send_relayed(&self, peer_session_id: &str, data: Bytes) -> Result<()> {
        let from = self.session_id().ok_or(ClientError::NotConnected)?;
        let payload = HashMap::from([
            ("type".to_string(), Value::String(DATA.to_string())),
            ("from".to_string(), Value::String(from)),
            ("data".to_string(), Value::Bytes(data.to_vec())),
        ]);
        let msg = Message::Publish(PublishMessage {
            address: signal_address(peer_session_id),
            signal: Some(SignalType::Event),
            value: None,
            payload: Some(Value::Map(payload)),
            samples: None,
            rate: None,
            id: None,
            phase: None,
            timestamp: None,
            timeline: None,
        });
        self.signal_tx
            .send(msg)
            .await
            .map_err(|e| ClientError::SendFailed(e.to_string()))
    }
}

impl P2PManager {
    /// If `payload`, a signal at `address`, carries data for this session,
    /// raise it as [`P2PEvent::Data`](super::P2PEvent::Data) and return true.
    pub(crate) fn deliver_relayed(&self, address: &str, payload: &Value) -> bool {
        let ours = self.session_id().map(|id| signal_address(&id));
        if ours.as_deref() != Some(address) {
            return false;
        }
        let Some((from, data)) = relayed(payload) else {
            return false;
        };
        self.emit(super::P2PEvent::Data {
            peer_session_id: from,
            data,
            reliable: true,
        });
        true
    }
}

/// The sender and bytes of a signal that carries data, if `payload` is one.
pub(super) fn relayed(payload: &Value) -> Option<(String, Bytes)> {
    let Value::Map(map) = payload else {
        return None;
    };
    if map.get("type")? != &Value::String(DATA.to_string()) {
        return None;
    }
    let (Value::String(from), Value::Bytes(data)) = (map.get("from")?, map.get("data")?) else {
        return None;
    };
    Some((from.clone(), Bytes::copy_from_slice(data)))
}
