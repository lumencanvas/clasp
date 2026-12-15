//! What the rules engine's actions write, applied and delivered like any
//! other SET or PUBLISH.

use bytes::Bytes;
use clasp_core::{codec, Message, PublishMessage, SetMessage, SignalType, Value};
use parking_lot::Mutex;
use std::sync::Arc;
use tracing::{debug, warn};

use super::Deliverer;
use crate::bus_interest::BusInterest;

impl Deliverer {
    /// Run `engine`'s rules for the writes this deliverer applies for
    /// clients: CLASP, MQTT and OSC alike.
    pub(crate) fn with_rules(
        mut self,
        engine: Option<Arc<Mutex<clasp_rules::RulesEngine>>>,
    ) -> Self {
        self.rules = engine;
        self
    }

    /// Run the rules a write from session `origin` triggers: apply their
    /// actions here, and send what they write to other pods over `bus`, as
    /// the write itself was.
    pub(crate) async fn trigger_rules(
        &self,
        address: &str,
        value: &Value,
        signal: SignalType,
        origin: &str,
        bus: Option<&BusInterest>,
    ) {
        let Some(engine) = &self.rules else {
            return;
        };
        let state = self.policy.state();
        let actions = engine
            .lock()
            .evaluate(address, value, signal, Some(origin), |addr| state.get(addr));
        if actions.is_empty() {
            return;
        }
        let frames = self.apply_rule_actions(actions);
        if let Some(bus) = bus.filter(|bus| bus.is_active()) {
            for (address, frame) in frames {
                bus.publish(&address, frame).await;
            }
        }
    }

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
        let set = SetMessage {
            address: address.to_string(),
            value,
            revision: None,
            lock: false,
            unlock: false,
            ttl: None,
        };
        match self.write_param(&set, &origin.to_string(), None) {
            Ok((_, frame)) => {
                debug!("Rule {} applied SET to {}", rule_id, address);
                frame
            }
            Err(e) => {
                warn!("Rule {} SET to {} failed: {:?}", rule_id, address, e);
                None
            }
        }
    }
}
