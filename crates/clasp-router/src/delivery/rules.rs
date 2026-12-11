//! What the rules engine's actions write, applied and delivered like any
//! other SET or PUBLISH.

use bytes::Bytes;
use clasp_core::{codec, Message, PublishMessage, SetMessage, SignalType, Value};
use tracing::{debug, warn};

use super::Deliverer;

impl Deliverer {
    /// Apply rule actions on this pod and deliver what they write to its
    /// subscribers. Returns each frame delivered, with its address, so a
    /// caller can send it to other pods. Actions carry an origin like
    /// "rule:my_rule_id" to prevent re-triggering.
    pub(crate) fn apply_rule_actions(
        &self,
        actions: Vec<clasp_rules::PendingAction>,
    ) -> Vec<(String, Bytes)> {
        let mut frames = Vec::new();
        for action in actions {
            match action.action {
                clasp_rules::RuleAction::Set { address, value } => {
                    if let Some(frame) =
                        self.rule_set(&action.rule_id, &action.origin, &address, value)
                    {
                        frames.push((address, frame));
                    }
                }
                clasp_rules::RuleAction::Publish {
                    address,
                    signal,
                    value,
                } => {
                    let message = Message::Publish(PublishMessage {
                        address: address.clone(),
                        signal: Some(signal),
                        value,
                        payload: None,
                        samples: None,
                        rate: None,
                        id: None,
                        phase: None,
                        timestamp: None,
                        timeline: None,
                    });
                    let subscribers = self.subscriptions.find_subscribers(&address, Some(signal));
                    if let Ok(frame) = codec::encode(&message) {
                        self.fanout(&message, &frame, &subscribers, None);
                        frames.push((address.clone(), frame));
                    }
                    debug!("Rule {} applied PUBLISH to {}", action.rule_id, address);
                }
                clasp_rules::RuleAction::SetFromTrigger { address, transform } => {
                    if let Some(current) = self.policy.state().get(&address) {
                        let transformed = transform.apply(&current);
                        if let Some(frame) =
                            self.rule_set(&action.rule_id, &action.origin, &address, transformed)
                        {
                            frames.push((address, frame));
                        }
                    }
                }
                clasp_rules::RuleAction::Delay { .. } => {
                    // Delay actions are handled at a higher level (relay timer tasks)
                }
            }
        }
        frames
    }

    /// Apply one rule SET and deliver it. The encoded SET, if it applied.
    fn rule_set(&self, rule_id: &str, origin: &str, address: &str, value: Value) -> Option<Bytes> {
        let writer: crate::session::SessionId = origin.to_string();
        let revision =
            match self
                .policy
                .state()
                .set(address, value.clone(), &writer, None, false, false, None)
            {
                Ok(revision) => revision,
                Err(e) => {
                    warn!("Rule {} SET to {} failed: {:?}", rule_id, address, e);
                    return None;
                }
            };
        let message = Message::Set(SetMessage {
            address: address.to_string(),
            value,
            revision: Some(revision),
            lock: false,
            unlock: false,
            ttl: None,
        });
        let frame = codec::encode(&message).ok()?;
        let subscribers = self
            .subscriptions
            .find_subscribers(address, Some(SignalType::Param));
        self.fanout(&message, &frame, &subscribers, None);
        debug!("Rule {} applied SET to {}", rule_id, address);
        Some(frame)
    }
}
