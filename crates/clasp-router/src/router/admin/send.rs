//! Sending from the console: a SET that applies only at a revision, and an
//! event, each delivered the way a client's would be.

use clasp_core::{codec, Address, Message, PublishMessage, SetMessage, SignalType, Value};

use super::{AdminError, RouterAdmin};
use crate::session::SessionId;
use crate::write_path::{self, WriteRefused};

/// A concrete address: valid, and not a pattern.
fn concrete(address: &str) -> Result<(), AdminError> {
    let parsed = Address::parse(address).map_err(|e| AdminError::InvalidAddress(e.to_string()))?;
    clasp_core::limits::check_address(address)
        .map_err(|e| AdminError::InvalidAddress(e.to_string()))?;
    if parsed.is_pattern() {
        return Err(AdminError::InvalidAddress(
            "a value goes to one address, not a pattern".into(),
        ));
    }
    Ok(())
}

impl RouterAdmin {
    /// [`set`](Self::set), applied only while the stored revision is
    /// `revision` (a client's conditional SET). A different revision is
    /// refused, with the store's conflict.
    pub async fn set_if(
        &self,
        address: &str,
        value: Value,
        actor: &str,
        revision: Option<u64>,
    ) -> Result<u64, AdminError> {
        concrete(address)?;
        let set = SetMessage {
            address: address.to_string(),
            value,
            revision,
            lock: false,
            unlock: false,
            ttl: None,
        };
        let set = write_path::transformed(self.transforms.as_ref(), &set).into_owned();
        codec::encode(&Message::Set(set.clone()))
            .map_err(|e| AdminError::TooLarge(e.to_string()))?;
        let writer: SessionId = format!("console:{actor}");
        let bus = Some(self.bus.as_ref());
        match write_path::write_param(&set, &writer, None, bus, &self.deliverer).await {
            Ok((revision, frame)) => {
                write_path::after_param_write(&set, frame, &writer, bus, &self.deliverer).await;
                Ok(revision)
            }
            Err(WriteRefused::Update(error)) => Err(AdminError::Refused(error)),
            Err(WriteRefused::Unavailable(reason)) => Err(AdminError::Unavailable(reason)),
        }
    }

    /// Publish an event at `address` as `console:<actor>`: delivered to
    /// subscribers here and on other pods, journaled and run through the
    /// rules, as a client's PUBLISH. Returns how many sessions on this pod
    /// it was delivered to.
    pub async fn publish(
        &self,
        address: &str,
        value: Value,
        actor: &str,
    ) -> Result<usize, AdminError> {
        concrete(address)?;
        let message = Message::Publish(PublishMessage {
            address: address.to_string(),
            signal: Some(SignalType::Event),
            value: Some(value),
            payload: None,
            samples: None,
            rate: None,
            id: None,
            phase: None,
            timestamp: None,
            timeline: None,
        });
        let frame = codec::encode(&message).map_err(|e| AdminError::TooLarge(e.to_string()))?;
        let subscribers = self
            .subscriptions
            .find_subscribers(address, Some(SignalType::Event));
        self.deliverer.fanout(&message, &frame, &subscribers, None);
        if self.bus.is_active() {
            self.bus.publish(address, frame).await;
        }
        let writer: SessionId = format!("console:{actor}");
        let Message::Publish(publish) = &message else {
            unreachable!()
        };
        #[cfg(feature = "journal")]
        self.state
            .journal_publish(address, SignalType::Event, publish.value.as_ref(), &writer);
        #[cfg(feature = "rules")]
        self.deliverer
            .trigger_rules(
                address,
                publish.value.as_ref().unwrap_or(&Value::Null),
                SignalType::Event,
                &writer,
                Some(self.bus.as_ref()),
            )
            .await;
        #[cfg(not(any(feature = "journal", feature = "rules")))]
        let _ = (publish, writer);
        Ok(subscribers.len())
    }
}
