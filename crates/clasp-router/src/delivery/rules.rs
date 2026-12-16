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
        let mut frames = Vec::new();
        for action in actions {
            match self.rule_step(action) {
                RuleStep::Set(rule_id, origin, set) => {
                    let stored =
                        crate::write_path::write_param(&set, &origin, None, bus, self).await;
                    frames.extend(rule_applied(&rule_id, set.address, stored));
                }
                RuleStep::Done(frame) => frames.extend(frame),
            }
        }
        if let Some(bus) = bus.filter(|bus| bus.is_active()) {
            for (address, frame) in frames {
                bus.publish(&address, frame).await;
            }
        }
    }

    /// Apply rule actions on this pod and deliver what they write to its
    /// subscribers, in this pod's memory even at a strict address (see
    /// [`execute_rule_actions`](Self::execute_rule_actions)). Returns each
    /// frame delivered, with its address. Actions carry an origin like
    /// "rule:my_rule_id" to prevent re-triggering.
    pub(crate) fn apply_rule_actions(
        &self,
        actions: Vec<clasp_rules::PendingAction>,
    ) -> Vec<(String, Bytes)> {
        let mut frames = Vec::new();
        for action in actions {
            match self.rule_step(action) {
                RuleStep::Set(rule_id, origin, set) => {
                    let stored = self
                        .write_param(&set, &origin, None)
                        .map_err(crate::write_path::WriteRefused::Update);
                    frames.extend(rule_applied(&rule_id, set.address, stored));
                }
                RuleStep::Done(frame) => frames.extend(frame),
            }
        }
        frames
    }

    /// Do what one rule action does on its own: deliver a PUBLISH, or make
    /// the SET to apply.
    fn rule_step(&self, action: clasp_rules::PendingAction) -> RuleStep {
        let set = |address: String, value: Value| SetMessage {
            address,
            value,
            revision: None,
            lock: false,
            unlock: false,
            ttl: None,
        };
        match action.action {
            clasp_rules::RuleAction::Set { address, value } => {
                RuleStep::Set(action.rule_id, action.origin, set(address, value))
            }
            clasp_rules::RuleAction::SetFromTrigger { address, transform } => {
                match self.policy.state().get(&address) {
                    Some(current) => {
                        let value = transform.apply(&current);
                        RuleStep::Set(action.rule_id, action.origin, set(address, value))
                    }
                    None => RuleStep::Done(None),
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
                debug!("Rule {} applied PUBLISH to {}", action.rule_id, address);
                let frame = codec::encode(&message).ok().map(|frame| {
                    self.fanout(&message, &frame, &subscribers, None);
                    (address, frame)
                });
                RuleStep::Done(frame)
            }
            // Delay actions are handled at a higher level (relay timer tasks)
            clasp_rules::RuleAction::Delay { .. } => RuleStep::Done(None),
        }
    }
}

/// What one rule action leaves to do.
enum RuleStep {
    /// A SET to apply, with the rule's id and origin.
    Set(String, String, SetMessage),
    /// Nothing more: the PUBLISH delivered, if any, with its address.
    Done(Option<(String, Bytes)>),
}

/// Log a rule SET's outcome; its frame for other pods, if it applied.
fn rule_applied(
    rule_id: &str,
    address: String,
    stored: Result<(u64, Option<Bytes>), crate::write_path::WriteRefused>,
) -> Option<(String, Bytes)> {
    match stored {
        Ok((_, frame)) => {
            debug!("Rule {} applied SET to {}", rule_id, address);
            frame.map(|frame| (address, frame))
        }
        Err(e) => {
            warn!("Rule {} SET to {} failed: {:?}", rule_id, address, e);
            None
        }
    }
}
