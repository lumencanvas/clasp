//! Signals from other pods: address fan-out, SETs applied revision-aware,
//! and frames for one session through this pod's mailbox.

use bytes::Bytes;
use clasp_core::{codec, Message, SignalType};
use tracing::debug;

use super::fanout::{describe, Frames, Judge};
use super::{raw, Deliverer};

/// Writer recorded for a Param applied from another pod. The bus SET
/// broadcast carries no origin session id, so a sentinel marks the value as
/// cross-pod. The `@` prefix keeps it from colliding with a real session id.
pub(crate) const REMOTE_WRITER: &str = "@remote";

impl Deliverer {
    /// Hand a frame that arrived in this pod's direct-delivery mailbox to
    /// the one session it is addressed to, if that session may see it.
    ///
    /// The sending pod looked the target up in the presence store and
    /// published a [`clasp_bus::DeliveryEnvelope`] to this pod's mailbox
    /// subject. This is the end of the line for the frame: if the session is
    /// not here, or the frame is not a PUBLISH, it is dropped. It is never
    /// forwarded again and never reaches the address fan-out.
    pub(crate) fn deliver_direct(
        &self,
        signal: &clasp_bus::InboundSignal,
        presence: &crate::presence::SessionPresence,
    ) {
        crate::telemetry::bus_received("direct");
        if !presence.is_enabled() || signal.subject != presence.mailbox_subject() {
            debug!(
                subject = %signal.subject,
                origin = %signal.origin,
                "Dropping a direct frame that is not for this pod's mailbox"
            );
            return;
        }
        let envelope = match clasp_bus::DeliveryEnvelope::decode(&signal.payload) {
            Ok(envelope) => envelope,
            Err(e) => {
                debug!(
                    origin = %signal.origin,
                    "Dropping a malformed direct-delivery envelope: {}", e
                );
                return;
            }
        };
        let message = match codec::decode(&envelope.frame) {
            Ok((message @ Message::Publish(_), _)) => message,
            _ => {
                debug!(
                    origin = %signal.origin,
                    "Dropping a direct-delivery envelope that does not hold a PUBLISH"
                );
                return;
            }
        };
        // Clone the handle out so the map shard is not held across the send.
        let target = self
            .sessions
            .get(&envelope.target_session)
            .map(|entry| std::sync::Arc::clone(entry.value()));
        let Some(target) = target else {
            presence.record_direct_miss(&envelope.target_session);
            return;
        };
        let Some((address, _, _)) = describe(&message) else {
            return;
        };
        let admit = Judge::new(&self.policy, address).admit(&target, &message);
        // The envelope does not carry a signal type. Every direct frame
        // today is a signalling Event, and Event has the right overflow
        // policy for one: reject the new frame and count it.
        if let Some(frame) = Frames::new(Some(&message), envelope.frame).get(admit) {
            let queued = raw::queue_tracked(&target, frame, SignalType::Event, None);
            crate::telemetry::delivered("direct", usize::from(queued));
        }
    }

    /// Fan a signal received from the cross-pod bus out to local
    /// subscribers.
    ///
    /// Only address-derived subjects reach this function. A PUBLISH is
    /// fanned out as is. A SET is first applied to local Param state
    /// revision-aware and only delivered if it was not stale. This does not
    /// publish back to the bus, which would loop.
    pub(crate) fn deliver_inbound(&self, signal: &clasp_bus::InboundSignal) {
        let payload: &[u8] = &signal.payload;
        let Ok((msg, _frame)) = codec::decode(payload) else {
            return;
        };
        match &msg {
            Message::Publish(pub_msg) => {
                crate::telemetry::bus_received("publish");
                let subscribers = self
                    .subscriptions
                    .find_subscribers(&pub_msg.address, pub_msg.signal);
                if subscribers.is_empty() {
                    return;
                }
                self.fanout(&msg, &Bytes::copy_from_slice(payload), &subscribers, None);
            }
            Message::Set(_) => {
                crate::telemetry::bus_received("set");
                self.deliver_remote_set(&msg, payload, &signal.origin)
            }
            _ => {}
        }
    }

    /// Apply `message`, a SET minted on pod `origin`, to local Param state and, if it
    /// changed anything, deliver `payload` (the encoded SET) to local
    /// subscribers.
    ///
    /// Shared by live cross-pod writes and late-joiner state replies, so
    /// both follow one ordering rule.
    pub(crate) fn deliver_remote_set(&self, message: &Message, payload: &[u8], origin: &str) {
        let Message::Set(set_msg) = message else {
            return;
        };
        // The broadcast SET always carries its assigned revision; without
        // one the write cannot be ordered, so drop it.
        let Some(revision) = set_msg.revision else {
            return;
        };
        // It applies only when (revision, minting pod id) is greater than
        // what this pod holds, so two pods that wrote at the same revision
        // settle on the same one. A stale or duplicate write is not
        // delivered. Applied and delivered in the address's write order.
        let _order = self.policy.state().write_order(&set_msg.address);
        if !self.policy.state().apply_remote(
            &set_msg.address,
            set_msg.value.clone(),
            revision,
            Some(origin),
            REMOTE_WRITER,
            set_msg.ttl,
        ) {
            return;
        }
        let subscribers = self
            .subscriptions
            .find_subscribers(&set_msg.address, Some(SignalType::Param));
        if subscribers.is_empty() {
            return;
        }
        self.fanout(
            message,
            &Bytes::copy_from_slice(payload),
            &subscribers,
            None,
        );
    }
}
