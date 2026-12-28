//! What the gateway sends the router: values, events, qualities, its
//! status, and an ANNOUNCE of every point when the devices change.

use clasp_bridge::BridgeEvent;
use clasp_core::{
    AnnounceMessage, BundleMessage, Message, SignalDefinition, SignalMeta, SignalType, Value,
};
use std::collections::HashMap;
use std::time::Instant;

use super::Gateway;

impl Gateway {
    /// Send what is waiting, the ANNOUNCE when the points changed, and the
    /// status if it is due.
    pub(super) async fn flush(&mut self) {
        self.status.points = self.points.values().filter(|k| !k.spec.event).count();
        self.status.bad = self
            .points
            .values()
            .filter_map(|k| k.quality.as_deref())
            .filter(|q| !q.starts_with("uncertain"))
            .count();
        let mut doubtful: Vec<String> = self
            .points
            .iter()
            .filter(|(_, k)| {
                k.quality
                    .as_deref()
                    .is_some_and(|q| q.starts_with("uncertain"))
            })
            .map(|(a, _)| self.relative(a).to_string())
            .collect();
        doubtful.sort();
        self.status.doubtful = doubtful;
        let offline = self
            .devices
            .values()
            .filter(|u| u.online == Some(false) || u.stale)
            .count();
        self.status.extra = vec![
            ("devices", Value::Int(self.devices.len() as i64)),
            ("offline", Value::Int(offline as i64)),
        ];
        if std::mem::take(&mut self.announce) {
            let announce = self.announcement();
            self.event(BridgeEvent::ToClasp(Box::new(Message::Announce(announce))))
                .await;
        }
        if let Some(status) = self.status.due(Instant::now()) {
            let at = format!("{}/_status", self.settings.namespace);
            self.set(at, status);
        }
        let mut messages = std::mem::take(&mut self.pending);
        let message = match messages.len() {
            0 => return,
            1 => messages.remove(0),
            _ => Message::Bundle(BundleMessage {
                timestamp: None,
                messages,
            }),
        };
        self.event(BridgeEvent::ToClasp(Box::new(message))).await;
    }

    fn announcement(&self) -> AnnounceMessage {
        let writes = self.settings.writes;
        let mut signals: Vec<SignalDefinition> = self
            .points
            .iter()
            // A point only written is no use while writes are off.
            .filter(|(_, k)| k.spec.readable || k.spec.event || writes)
            .map(|(address, k)| {
                let access = match (k.spec.readable || k.spec.event, k.spec.writable && writes) {
                    (true, true) => "rw",
                    (false, true) => "w",
                    _ => "r",
                };
                SignalDefinition {
                    address: address.clone(),
                    signal_type: if k.spec.event {
                        SignalType::Event
                    } else {
                        SignalType::Param
                    },
                    datatype: Some(k.spec.datatype.to_string()),
                    access: Some(access.to_string()),
                    meta: Some(SignalMeta {
                        unit: k.spec.unit.clone(),
                        range: k.spec.range,
                        default: None,
                        description: k.spec.description.clone(),
                    }),
                }
            })
            .collect();
        signals.sort_by(|a, b| a.address.cmp(&b.address));
        let text = |s: String| Value::String(s);
        AnnounceMessage {
            namespace: self.settings.namespace.clone(),
            signals,
            meta: Some(HashMap::from([
                ("protocol".to_string(), text(self.settings.protocol.into())),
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
