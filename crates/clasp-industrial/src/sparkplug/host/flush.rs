//! What the gateway sends the router: values, qualities, its status, and
//! an ANNOUNCE of every metric after a birth.

use clasp_bridge::BridgeEvent;
use clasp_core::{
    AnnounceMessage, BundleMessage, Message, SetMessage, SignalDefinition, SignalMeta, SignalType,
    Value,
};
use std::collections::HashMap;
use std::time::Instant;

use super::Gateway;
use crate::sparkplug::value::announced;

impl Gateway {
    /// Send what is waiting, the status if it is due, and the ANNOUNCE
    /// after a birth.
    pub(super) async fn flush(&mut self) {
        self.status.points = self.metrics.len();
        self.status.bad = self
            .metrics
            .values()
            .filter(|k| k.quality.is_some())
            .count();
        let nodes = self.online.iter().filter(|w| w.device.is_none()).count();
        self.status.extra = vec![
            ("nodes", Value::Int(nodes as i64)),
            ("devices", Value::Int((self.online.len() - nodes) as i64)),
        ];
        if std::mem::take(&mut self.announce) {
            let announce = self.announcement();
            self.event(BridgeEvent::ToClasp(Box::new(Message::Announce(announce))))
                .await;
        }
        if let Some(status) = self.status.due(Instant::now()) {
            let at = format!("{}/_status", self.settings.namespace);
            self.pending.push((at, status));
        }
        let mut sets: Vec<Message> = std::mem::take(&mut self.pending)
            .into_iter()
            .map(|(address, value)| {
                Message::Set(SetMessage {
                    address,
                    value,
                    revision: None,
                    lock: false,
                    unlock: false,
                    ttl: None,
                })
            })
            .collect();
        let message = match sets.len() {
            0 => return,
            1 => sets.remove(0),
            _ => Message::Bundle(BundleMessage {
                timestamp: None,
                messages: sets,
            }),
        };
        self.event(BridgeEvent::ToClasp(Box::new(message))).await;
    }

    fn announcement(&self) -> AnnounceMessage {
        let mut signals: Vec<SignalDefinition> = self
            .metrics
            .iter()
            .map(|(address, k)| SignalDefinition {
                address: address.clone(),
                signal_type: SignalType::Param,
                datatype: Some(announced(k.datatype).to_string()),
                access: Some(
                    if self.settings.writes && !k.read_only {
                        "rw"
                    } else {
                        "r"
                    }
                    .to_string(),
                ),
                meta: Some(SignalMeta {
                    unit: k.unit.clone(),
                    range: k.range,
                    default: None,
                    description: k.description.clone(),
                }),
            })
            .collect();
        signals.sort_by(|a, b| a.address.cmp(&b.address));
        let text = |s: String| Value::String(s);
        AnnounceMessage {
            namespace: self.settings.namespace.clone(),
            signals,
            meta: Some(HashMap::from([
                ("protocol".to_string(), text("sparkplug".into())),
                ("target".to_string(), text(self.settings.target())),
                (
                    "status".to_string(),
                    text(format!("{}/_status", self.settings.namespace)),
                ),
            ])),
        }
    }

    pub(super) async fn event(&mut self, event: BridgeEvent) {
        // The host has gone when this fails; the closed command channel
        // ends the loop.
        let _ = self.events.send(event).await;
    }
}
