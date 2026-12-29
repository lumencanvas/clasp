//! What the MTConnect gateway tests share: a watch on what a gateway
//! publishes, and a machine for the agent in memory to serve.

#![allow(dead_code)]

use clasp_bridge::BridgeEvent;
use clasp_core::{Message, Value};
use mtconnect::{Category, DataItem, Device};
use std::collections::HashMap;
use std::time::Duration;
use tokio::sync::mpsc;

pub struct Seen {
    pub events: mpsc::Receiver<BridgeEvent>,
    pub values: HashMap<String, Value>,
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

    pub fn at(&self, address: &str) -> Option<&Value> {
        self.values.get(address)
    }

    pub fn state(&self) -> Option<&str> {
        match self.values.get("/shop/_status") {
            Some(Value::Map(map)) => match map.get("state") {
                Some(Value::String(s)) => Some(s),
                _ => None,
            },
            _ => None,
        }
    }
}

pub fn machine() -> Device {
    Device::new(
        "vmc",
        "VMC 3",
        vec![
            DataItem::new("avail", Category::Event, "AVAILABILITY"),
            DataItem::new("Xabs", Category::Sample, "POSITION")
                .named("Xact")
                .units("MILLIMETER")
                .at(&["base", "X"]),
            DataItem::new("parts", Category::Event, "PART_COUNT"),
            DataItem::new("temp", Category::Sample, "TEMPERATURE").units("CELSIUS"),
            DataItem::new("system", Category::Condition, "SYSTEM"),
        ],
    )
}

pub fn map_get<'a>(value: Option<&'a Value>, key: &str) -> Option<&'a Value> {
    match value {
        Some(Value::Map(map)) => map.get(key),
        _ => None,
    }
}
