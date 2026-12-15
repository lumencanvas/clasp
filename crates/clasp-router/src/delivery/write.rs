//! Param writes that are applied here and delivered at once, in one order
//! per address (see [`RouterState::write_order`]).

use bytes::Bytes;
use clasp_core::state::UpdateError;
use clasp_core::{codec, Message, SetMessage, SignalType, Value};

use super::Deliverer;
use crate::session::SessionId;
#[cfg(doc)]
use crate::state::RouterState;

impl Deliverer {
    /// Apply `set` for `writer` and deliver it, with the revision it got,
    /// to this pod's subscribers except `exclude`. Returns the revision and
    /// the encoded SET, for the bus.
    ///
    /// Another write to the address waits until this one is queued for
    /// every subscriber, so they all get the writes in revision order.
    pub(crate) fn write_param(
        &self,
        set: &SetMessage,
        writer: &SessionId,
        exclude: Option<&SessionId>,
    ) -> Result<(u64, Option<Bytes>), UpdateError> {
        let state = self.policy.state();
        let _order = state.write_order(&set.address);
        let revision = state.apply_set(set, writer)?;
        let mut stamped = set.clone();
        stamped.revision = Some(revision);
        Ok((
            revision,
            self.deliver_applied(Message::Set(stamped), exclude),
        ))
    }

    /// Apply a param write from outside the router, such as a federation
    /// peer, and deliver it to this pod's subscribers, in order with every
    /// other write to `address`. `revision` is the optimistic-lock check,
    /// as in a SET. Returns the revision the write got.
    pub fn write(
        &self,
        address: &str,
        value: Value,
        writer: &str,
        revision: Option<u64>,
    ) -> Result<u64, UpdateError> {
        let state = self.policy.state();
        let _order = state.write_order(address);
        let writer: SessionId = writer.to_string();
        let applied = state.set(
            address,
            value.clone(),
            &writer,
            revision,
            false,
            false,
            None,
        )?;
        let message = Message::Set(SetMessage {
            address: address.to_string(),
            value,
            revision: Some(applied),
            lock: false,
            unlock: false,
            ttl: None,
        });
        self.deliver_applied(message, None);
        Ok(applied)
    }

    /// Deliver a SET that is already applied; the encoded SET.
    fn deliver_applied(&self, message: Message, exclude: Option<&SessionId>) -> Option<Bytes> {
        let Message::Set(set) = &message else {
            return None;
        };
        let subscribers = self
            .subscriptions
            .find_subscribers(&set.address, Some(SignalType::Param));
        #[cfg(feature = "metrics")]
        metrics::histogram!("clasp_broadcast_fanout").record(subscribers.len() as f64);
        let frame = codec::encode(&message).ok()?;
        self.fanout(&message, &frame, &subscribers, exclude);
        Some(frame)
    }
}
