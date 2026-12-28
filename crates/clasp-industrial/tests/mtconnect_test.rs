//! The MTConnect gateway against an agent in this process: learned data
//! items, samples, events, conditions, unavailable values, writes refused,
//! an agent that restarts, and one that goes away and comes back.

#![cfg(feature = "mtconnect")]

use clasp_bridge::{BridgeEvent, BridgeSpec};
use clasp_core::{Message, SetMessage, Value};
use mtconnect::server::Agent;
use mtconnect::{Category, DataItem, Device, Level};
use serde_json::json;
use std::collections::HashMap;
use std::time::Duration;
use tokio::sync::mpsc;

struct Seen {
    events: mpsc::Receiver<BridgeEvent>,
    values: HashMap<String, Value>,
    errors: Vec<String>,
}

impl Seen {
    async fn until(&mut self, check: impl Fn(&Seen) -> bool) -> bool {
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

    fn at(&self, address: &str) -> Option<&Value> {
        self.values.get(address)
    }

    fn state(&self) -> Option<&str> {
        match self.values.get("/shop/_status") {
            Some(Value::Map(map)) => match map.get("state") {
                Some(Value::String(s)) => Some(s),
                _ => None,
            },
            _ => None,
        }
    }
}

fn machine() -> Device {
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

fn map_get<'a>(value: Option<&'a Value>, key: &str) -> Option<&'a Value> {
    match value {
        Some(Value::Map(map)) => map.get(key),
        _ => None,
    }
}

#[tokio::test]
async fn an_agent_s_machines_come_in_and_follow_every_change() {
    let agent = Agent::bind("127.0.0.1:0", 1, vec![machine()])
        .await
        .unwrap();
    agent.set("avail", "AVAILABLE");
    agent.set("Xabs", "10.5");
    agent.set_condition("system", Level::Normal, "");
    let addr = agent.local_addr();
    let mut bridge = clasp_industrial::create_bridge(BridgeSpec {
        id: "shop".into(),
        protocol: "mtconnect".into(),
        addr: addr.to_string(),
        options: Some(json!({"namespace": "/shop", "interval_ms": 100, "timeout_ms": 500})),
        ..Default::default()
    })
    .unwrap();
    let events = bridge.start().await.unwrap();
    let mut seen = Seen {
        events,
        values: HashMap::new(),
        errors: Vec::new(),
    };
    assert!(
        seen.until(|s| s.at("/shop/VMC_3/Xact").is_some() && s.state() == Some("up"))
            .await,
        "{:?} {:?}",
        seen.values,
        seen.errors
    );
    assert_eq!(seen.at("/shop/VMC_3/Xact"), Some(&Value::Float(10.5)));
    assert_eq!(
        seen.at("/shop/VMC_3/avail"),
        Some(&Value::String("AVAILABLE".into()))
    );
    assert_eq!(
        map_get(seen.at("/shop/VMC_3/system"), "level"),
        Some(&Value::String("NORMAL".into()))
    );
    // Never reported: null, and its quality says why.
    assert_eq!(seen.at("/shop/VMC_3/temp"), Some(&Value::Null));
    assert!(
        matches!(seen.at("/shop/_quality/VMC_3/temp"), Some(Value::String(q)) if q.starts_with("unavailable"))
    );

    // Every change comes through, conditions with their text.
    agent.set("parts", "7");
    agent.set("temp", "41.5");
    agent.set_condition("system", Level::Fault, "Spindle overload");
    assert!(
        seen.until(|s| s.at("/shop/VMC_3/parts") == Some(&Value::Int(7))
            && s.at("/shop/VMC_3/temp") == Some(&Value::Float(41.5))
            && map_get(s.at("/shop/VMC_3/system"), "level")
                == Some(&Value::String("FAULT".into())))
            .await,
        "{:?}",
        seen.values
    );
    assert_eq!(seen.at("/shop/_quality/VMC_3/temp"), Some(&Value::Null));
    assert_eq!(
        map_get(seen.at("/shop/VMC_3/system"), "text"),
        Some(&Value::String("Spindle overload".into()))
    );
    // The machine goes off: values kept, quality unavailable.
    agent.set("Xabs", "UNAVAILABLE");
    assert!(
        seen.until(|s| s
            .at("/shop/_quality/VMC_3/Xact")
            .is_some_and(|q| q != &Value::Null))
            .await
    );
    assert_eq!(seen.at("/shop/VMC_3/Xact"), Some(&Value::Float(10.5)));

    // A write is refused and the value put back.
    seen.values.remove("/shop/VMC_3/parts");
    bridge
        .send(Message::Set(SetMessage {
            address: "/shop/VMC_3/parts".into(),
            value: Value::Int(0),
            revision: None,
            lock: false,
            unlock: false,
            ttl: None,
        }))
        .await
        .unwrap();
    assert!(
        seen.until(|s| s.at("/shop/VMC_3/parts") == Some(&Value::Int(7)))
            .await
    );

    // The agent restarts, with a new instance and its numbers from 1.
    drop(agent);
    assert!(seen.until(|s| s.state() == Some("down")).await);
    let agent = Agent::bind(&addr.to_string(), 2, vec![machine()])
        .await
        .unwrap();
    agent.set("Xabs", "-3");
    agent.set("parts", "8");
    assert!(
        seen.until(|s| s.state() == Some("up")
            && s.at("/shop/VMC_3/Xact") == Some(&Value::Float(-3.0))
            && s.at("/shop/VMC_3/parts") == Some(&Value::Int(8)))
            .await,
        "{:?}",
        seen.values
    );
    bridge.stop().await.unwrap();
}

#[tokio::test]
async fn a_gateway_that_falls_behind_reads_the_current_state() {
    let agent = Agent::bind("127.0.0.1:0", 1, vec![machine()])
        .await
        .unwrap();
    agent.set_capacity(8);
    let mut bridge = clasp_industrial::create_bridge(BridgeSpec {
        id: "shop".into(),
        protocol: "mtconnect".into(),
        addr: agent.url(),
        options: Some(json!({"namespace": "/shop", "interval_ms": 300, "count": 2})),
        ..Default::default()
    })
    .unwrap();
    let events = bridge.start().await.unwrap();
    let mut seen = Seen {
        events,
        values: HashMap::new(),
        errors: Vec::new(),
    };
    assert!(seen.until(|s| s.state() == Some("up")).await);
    // More than the agent holds, between two asks.
    for i in 0..40 {
        agent.set("Xabs", &i.to_string());
    }
    assert!(
        seen.until(|s| s.at("/shop/VMC_3/Xact") == Some(&Value::Float(39.0)))
            .await,
        "{:?}",
        seen.values
    );
    bridge.stop().await.unwrap();
}

#[tokio::test]
async fn devices_and_paths_shape_the_addresses() {
    let other = Device::new(
        "lathe",
        "Lathe",
        vec![DataItem::new("lavail", Category::Event, "AVAILABILITY")],
    );
    let agent = Agent::bind("127.0.0.1:0", 1, vec![machine(), other])
        .await
        .unwrap();
    let mut bridge = clasp_industrial::create_bridge(BridgeSpec {
        id: "shop".into(),
        protocol: "mtconnect".into(),
        addr: agent.url(),
        options: Some(json!({"namespace": "/shop", "devices": "VMC 3", "paths": true})),
        ..Default::default()
    })
    .unwrap();
    let events = bridge.start().await.unwrap();
    let mut seen = Seen {
        events,
        values: HashMap::new(),
        errors: Vec::new(),
    };
    assert!(
        seen.until(|s| s.at("/shop/VMC_3/base/X/Xact").is_some())
            .await,
        "{:?}",
        seen.values
    );
    assert!(seen.values.keys().all(|k| !k.contains("Lathe")));
    bridge.stop().await.unwrap();
}
