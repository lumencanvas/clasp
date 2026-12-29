//! What a test of the IEC 61850 gateway has seen of its bridge: each
//! address's last value and every value it was given (an event's
//! too), and the errors.

#![allow(dead_code)]

use clasp_bridge::BridgeEvent;
use clasp_core::{Message, Value};
use std::collections::HashMap;
use std::time::Duration;
use tokio::sync::mpsc;

pub struct Seen {
    pub events: mpsc::Receiver<BridgeEvent>,
    pub values: HashMap<String, Value>,
    /// Every value each address was given, in order.
    pub history: HashMap<String, Vec<Value>>,
    pub errors: Vec<String>,
}

impl Seen {
    pub async fn until(&mut self, check: impl Fn(&Seen) -> bool) -> bool {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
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
                        match message {
                            Message::Set(set) => {
                                self.history
                                    .entry(set.address.clone())
                                    .or_default()
                                    .push(set.value.clone());
                                self.values.insert(set.address, set.value);
                            }
                            // An event is kept in the history only.
                            Message::Publish(p) => {
                                if let Some(value) = p.value {
                                    self.history.entry(p.address).or_default().push(value);
                                }
                            }
                            _ => {}
                        }
                    }
                }
                BridgeEvent::Error(e) => self.errors.push(e),
                _ => {}
            }
        }
        true
    }

    pub fn at(&self, address: &str) -> Option<&Value> {
        self.values.get(address)
    }

    pub fn status(&self, key: &str) -> Option<Value> {
        match self.at("/bay/_status") {
            Some(Value::Map(m)) => m.get(key).cloned(),
            _ => None,
        }
    }

    pub fn state(&self) -> Option<String> {
        match self.status("state") {
            Some(Value::String(s)) => Some(s),
            _ => None,
        }
    }
}

impl Seen {
    pub fn new(events: mpsc::Receiver<BridgeEvent>) -> Seen {
        Seen {
            events,
            values: HashMap::new(),
            history: HashMap::new(),
            errors: Vec::new(),
        }
    }
}
