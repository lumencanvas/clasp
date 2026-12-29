//! The router's per-session rate limit, applied to MQTT clients.
//!
//! A PUBLISH costs one, a SUBSCRIBE or UNSUBSCRIBE one per topic. A refused
//! PUBLISH is acknowledged and dropped, as one outside the client's scopes
//! is (MQTT 3.1.1 has no way to refuse one short of closing the
//! connection, and an unacknowledged one is sent again). A refused
//! SUBSCRIBE is answered with a SUBACK that fails every filter.

use super::conn::MqttStream;
use crate::error::Result;
use crate::session::Session;
use crate::RateAdmit;
use bytes::BytesMut;
use mqttbytes::v4::{Packet, PubAck, SubAck, SubscribeReasonCode};
use mqttbytes::QoS;
use tokio::io::AsyncWriteExt;
use tracing::warn;

fn cost(packet: &Packet) -> u32 {
    let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX).max(1);
    match packet {
        Packet::Publish(_) => 1,
        Packet::Subscribe(s) => count(s.filters.len()),
        Packet::Unsubscribe(u) => count(u.topics.len()),
        _ => 0,
    }
}

/// `true` when the packet is over the session's rate limit and has been
/// dealt with here.
pub(super) async fn refused(
    packet: &Packet,
    session: Option<&Session>,
    client_id: &str,
    stream: &mut MqttStream,
) -> Result<bool> {
    let (cost, Some(session)) = (cost(packet), session) else {
        return Ok(false);
    };
    if cost == 0 {
        return Ok(false);
    }
    // Every packet that carries a message passes here: count it for the
    // console's client list.
    session.outbox.received();
    let RateAdmit::Refused { first } = session.take_rate(cost) else {
        return Ok(false);
    };
    if first {
        warn!("MQTT client {client_id} is over the rate limit; dropping its packets");
    }
    let mut buf = BytesMut::new();
    match packet {
        Packet::Subscribe(subscribe) => {
            let suback = SubAck {
                pkid: subscribe.pkid,
                return_codes: vec![SubscribeReasonCode::Failure; subscribe.filters.len()],
            };
            suback.write(&mut buf)?;
        }
        Packet::Publish(publish) if publish.qos == QoS::AtLeastOnce => {
            PubAck { pkid: publish.pkid }.write(&mut buf)?;
        }
        _ => {}
    }
    if !buf.is_empty() {
        stream.write_all(&buf).await?;
    }
    Ok(true)
}
