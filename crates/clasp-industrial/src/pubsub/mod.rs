//! OPC UA PubSub subscribers, on the `opcua-pubsub` crate.
//!
//! Publishers (PLCs, drives, gateways) send their data sets without a
//! session: as UADP datagrams to a UDP multicast group
//! (`opc.udp://239.0.0.1:4840`), or as UADP or JSON messages to an MQTT
//! broker (`mqtt://broker`, topics `opcua/#` unless told). The gateway
//! takes every data set it hears, with no list of points: a field is
//! `<namespace>/<publisher>/<data set>/<field>`, the data set by its
//! metadata's name (or its writer's, or its writer id) and the field by
//! its name (or `field<n>` when nothing names it).
//!
//! Metadata names the fields, types them, gives their units, and is
//! needed to read RawData at all. It comes from the publisher (a
//! discovery announcement over UDP, which the gateway asks for when it
//! hears a writer it does not know, or a `ua-metadata` message on the
//! broker), or from the `datasets` option for publishers that send none.
//!
//! A field whose status is bad keeps its last value with the status's
//! name as its quality; an uncertain one is published and counted in
//! doubt. A data set that falls silent for three times as long as it
//! usually takes (at least a second, or `stale_ms`) is in doubt until it
//! is heard again. Events go out as events at the data set's address,
//! a map of their fields. Lost and late messages, by their sequence
//! numbers, are counted in `_status`. Chunked messages are put back
//! together; secured ones are counted and not read. PubSub is read here:
//! a write is refused and the value put back.

mod gateway;
mod receive;
mod sets;
mod settings;
mod socket;
mod values;

use async_trait::async_trait;
use clasp_bridge::{Bridge, BridgeConfig, BridgeError, BridgeEvent, Result};
use clasp_core::{Message, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::browse::{Browsed, Found, MOST_FOUND};
pub use sets::Known;
pub use settings::{Settings, Transport, OPTIONS, PORT};

/// A gateway to the publishers at one address.
pub struct PubSubGateway {
    config: BridgeConfig,
    settings: Arc<Settings>,
    commands: Option<mpsc::Sender<(String, Value)>>,
    task: Option<JoinHandle<()>>,
}

impl PubSubGateway {
    pub fn new(name: &str, settings: Settings) -> PubSubGateway {
        PubSubGateway {
            config: BridgeConfig {
                name: name.to_string(),
                protocol: "opcua-pubsub".into(),
                bidirectional: true,
                options: HashMap::new(),
            },
            settings: Arc::new(settings),
            commands: None,
            task: None,
        }
    }
}

#[async_trait]
impl Bridge for PubSubGateway {
    fn config(&self) -> &BridgeConfig {
        &self.config
    }

    async fn start(&mut self) -> Result<mpsc::Receiver<BridgeEvent>> {
        if self.is_running() {
            return Err(BridgeError::Other("already running".into()));
        }
        let (events, receiver) = mpsc::channel(256);
        let (commands, inbox) = mpsc::channel(256);
        let gateway = gateway::Gateway::new(Arc::clone(&self.settings), events);
        self.commands = Some(commands);
        self.task = Some(tokio::spawn(gateway.run(inbox)));
        Ok(receiver)
    }

    async fn stop(&mut self) -> Result<()> {
        self.commands = None;
        if let Some(mut task) = self.task.take() {
            if tokio::time::timeout(Duration::from_secs(4), &mut task)
                .await
                .is_err()
            {
                task.abort();
            }
        }
        Ok(())
    }

    async fn send(&self, message: Message) -> Result<()> {
        let Message::Set(set) = message else {
            return Ok(());
        };
        let Some(commands) = &self.commands else {
            return Err(BridgeError::Send("the gateway is not running".into()));
        };
        commands
            .send((set.address, set.value))
            .await
            .map_err(|_| BridgeError::Send("the gateway has stopped".into()))
    }

    fn is_running(&self) -> bool {
        self.task.as_ref().is_some_and(|t| !t.is_finished())
    }

    fn namespace(&self) -> &str {
        &self.settings.namespace
    }

    fn sends_held_values(&self) -> bool {
        false
    }
}

/// Listen for `settings.browse_for`, then say what was heard: publishers
/// at the top, a publisher's data sets at `<publisher>`, a data set's
/// fields, with their values, at `<publisher>/<data set>`.
pub async fn browse(settings: &Settings, at: Option<&str>) -> std::result::Result<Browsed, String> {
    let mut gateway = PubSubGateway::new("browse", settings.clone());
    let mut events = gateway.start().await.map_err(|e| e.to_string())?;
    let mut signals = Vec::new();
    let mut values: HashMap<String, Value> = HashMap::new();
    let deadline = tokio::time::Instant::now() + settings.browse_for;
    while let Ok(Some(event)) = tokio::time::timeout_at(deadline, events.recv()).await {
        let BridgeEvent::ToClasp(message) = event else {
            continue;
        };
        let messages = match *message {
            Message::Bundle(b) => b.messages,
            other => vec![other],
        };
        for m in messages {
            match m {
                Message::Announce(a) => signals = a.signals,
                Message::Set(s) => {
                    values.insert(s.address, s.value);
                }
                _ => {}
            }
        }
    }
    let _ = gateway.stop().await;
    let mut waiting = 0;
    if let Some(Value::Map(status)) = values.get(&format!("{}/_status", settings.namespace)) {
        if let Some(Value::String(e)) = status.get("error") {
            if signals.is_empty() {
                return Err(e.clone());
            }
        }
        waiting = status.get("waiting").and_then(Value::as_i64).unwrap_or(0);
    }
    let at = at.map(|a| a.trim_matches('/')).filter(|a| !a.is_empty());
    let prefix = format!("{}/", settings.namespace);
    let mut found = Vec::new();
    let mut seen = HashSet::new();
    let mut children: BTreeMap<String, HashSet<String>> = BTreeMap::new();
    for s in &signals {
        let Some(rel) = s.address.strip_prefix(&prefix) else {
            continue;
        };
        let parts: Vec<&str> = rel.splitn(3, '/').collect();
        if parts.len() < 3 {
            continue;
        }
        let depth = at.map_or(0, |a| a.split('/').count());
        let inside = at.is_none_or(|a| rel.starts_with(&format!("{a}/")));
        if !inside || depth > 2 {
            continue;
        }
        if depth < 2 {
            let opened = parts[..=depth].join("/");
            children
                .entry(opened.clone())
                .or_default()
                .insert(parts[depth + 1].to_string());
            if seen.insert(opened.clone()) {
                found.push(Found {
                    source: opened,
                    name: parts[depth].to_string(),
                    label: None,
                    class: if depth == 0 { "folder" } else { "object" },
                    opens: true,
                    data_type: None,
                    kind: None,
                    readable: true,
                    writable: false,
                    value: None,
                    unit: None,
                    range: None,
                    description: None,
                });
            }
            continue;
        }
        let meta = s.meta.as_ref();
        found.push(Found {
            source: rel.to_string(),
            name: parts[2].to_string(),
            label: None,
            class: "variable",
            opens: false,
            data_type: s.datatype.clone(),
            kind: None,
            readable: true,
            writable: false,
            value: values.get(&s.address).cloned(),
            unit: meta.and_then(|m| m.unit.clone()),
            range: None,
            description: meta.and_then(|m| m.description.clone()),
        });
    }
    for f in &mut found {
        if let Some(n) = children.get(&f.source).map(HashSet::len) {
            let what = if f.class == "folder" {
                "data set"
            } else {
                "field"
            };
            f.description = Some(format!("{n} {what}{}", if n == 1 { "" } else { "s" }));
        }
    }
    // RawData heard, but its metadata not yet: say so, not "nothing".
    if found.is_empty() && waiting > 0 {
        let what = if waiting == 1 {
            "1 data set heard waits for its metadata".to_string()
        } else {
            format!("{waiting} data sets heard wait for their metadata")
        };
        return Err(format!(
            "{what}, sent as RawData: give it under datasets, or listen longer \
             (browse_ms) for the publisher to announce it"
        ));
    }
    let more = found.len() > MOST_FOUND;
    found.truncate(MOST_FOUND);
    Ok(Browsed {
        at: at.unwrap_or("").to_string(),
        found,
        more,
    })
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
