//! What the ADS tests share: the PLC in memory, and a watch on what a
//! gateway publishes.

#![allow(dead_code)]

pub mod device;

use clasp_bridge::{Bridge, BridgeEvent, BridgeSpec};
use clasp_core::{Message, SetMessage, Value};
use std::collections::HashMap;
use std::time::Duration;
use tokio::sync::mpsc;

pub struct Seen {
    pub namespace: String,
    events: mpsc::Receiver<BridgeEvent>,
    pub values: HashMap<String, Value>,
    pub errors: Vec<String>,
}

impl Seen {
    pub async fn start(bridge: &mut Box<dyn Bridge>, namespace: &str) -> Seen {
        Seen {
            namespace: namespace.into(),
            events: bridge.start().await.unwrap(),
            values: HashMap::new(),
            errors: Vec::new(),
        }
    }

    pub async fn until(&mut self, check: impl Fn(&Seen) -> bool) -> bool {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while !check(self) {
            let Ok(Some(event)) = tokio::time::timeout_at(deadline, self.events.recv()).await
            else {
                return false;
            };
            match event {
                BridgeEvent::ToClasp(message) => {
                    let messages = match *message {
                        Message::Bundle(bundle) => bundle.messages,
                        other => vec![other],
                    };
                    for message in messages {
                        if let Message::Set(set) = message {
                            self.values.insert(set.address, set.value);
                        }
                    }
                }
                BridgeEvent::Error(e) => self.errors.push(e),
                _ => {}
            }
        }
        true
    }

    pub fn at(&self, name: &str) -> Option<&Value> {
        self.values.get(&format!("{}/{name}", self.namespace))
    }

    fn status(&self, field: &str) -> Option<&str> {
        match self.at("_status") {
            Some(Value::Map(map)) => match map.get(field) {
                Some(Value::String(s)) => Some(s),
                _ => None,
            },
            _ => None,
        }
    }

    pub fn state(&self) -> Option<&str> {
        self.status("state")
    }

    pub fn error(&self) -> String {
        self.status("error").unwrap_or_default().to_string()
    }

    pub fn quality(&self, name: &str) -> String {
        match self.at(&format!("_quality/{name}")) {
            Some(Value::String(why)) => why.clone(),
            other => panic!("{name}: {other:?}"),
        }
    }
}

pub fn set(address: &str, value: Value) -> Message {
    Message::Set(SetMessage {
        address: address.into(),
        value,
        revision: None,
        lock: false,
        unlock: false,
        ttl: None,
    })
}

pub fn spec(id: &str, addr: &str, options: serde_json::Value) -> BridgeSpec {
    BridgeSpec {
        id: id.into(),
        protocol: "ads".into(),
        addr: addr.into(),
        options: Some(options),
        ..Default::default()
    }
}
