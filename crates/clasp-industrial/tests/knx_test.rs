//! The KNX gateway against knust's tunnel server, standing in for a KNX
//! IP interface and the devices behind it: values asked for on connect,
//! telegrams from the bus, writes with their datapoint types, a read only
//! point refused, and an interface that goes away and comes back.

#![cfg(feature = "knx")]

use clasp_bridge::{BridgeEvent, BridgeSpec};
use clasp_core::{Message, SetMessage, Value};
use knust::protocol::address::{Address, RawGroupAddress};
use knust::protocol::telegram::{Telegram, TelegramType};
use knust::transport::TunnelServer;
use knust::IndividualAddress;
use serde_json::json;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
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
        match self.values.get("/home/_status") {
            Some(Value::Map(map)) => match map.get("state") {
                Some(Value::String(s)) => Some(s),
                _ => None,
            },
            _ => None,
        }
    }
}

/// A bus behind the interface: it answers reads from what it holds and
/// keeps what is written.
struct Bus {
    server: Arc<TunnelServer>,
    held: Arc<Mutex<HashMap<RawGroupAddress, Vec<u8>>>>,
    task: tokio::task::JoinHandle<()>,
}

impl Bus {
    async fn bind(addr: &str, held: Arc<Mutex<HashMap<RawGroupAddress, Vec<u8>>>>) -> Bus {
        let addr: SocketAddr = addr.parse().unwrap();
        let server = TunnelServer::bind(addr, IndividualAddress::new(1, 1, 240))
            .await
            .expect("bind");
        let mut heard = server.subscribe();
        let (answers, held_by) = (Arc::clone(&server), Arc::clone(&held));
        let task = tokio::spawn(async move {
            while let Ok(t) = heard.recv().await {
                let Address::Group(ga) = t.destination else {
                    continue;
                };
                match t.telegram_type {
                    TelegramType::GroupValueRead => {
                        let value = held_by.lock().unwrap().get(&ga).cloned();
                        if let Some(payload) = value {
                            let mut answer = Telegram::group_write(ga, payload.clone());
                            answer.telegram_type = TelegramType::GroupValueResponse;
                            answer.compact_payload =
                                payload.len() == 1 && payload[0] < 64 && t.compact_payload;
                            answer.source = IndividualAddress::new(1, 1, 5);
                            let _ = answers.send(answer).await;
                        }
                    }
                    TelegramType::GroupValueWrite => {
                        held_by.lock().unwrap().insert(ga, t.payload.clone());
                    }
                    _ => {}
                }
            }
        });
        Bus { server, held, task }
    }

    fn addr(&self) -> SocketAddr {
        self.server.local_addr()
    }

    /// A device on the bus writes to a group.
    async fn write(&self, ga: &str, payload: Vec<u8>, compact: bool) {
        let ga: RawGroupAddress = ga.parse().unwrap();
        self.held.lock().unwrap().insert(ga, payload.clone());
        let mut t = Telegram::group_write(ga, payload);
        t.compact_payload = compact;
        t.source = IndividualAddress::new(1, 1, 7);
        self.server.send(t).await.unwrap();
    }

    fn held(&self, ga: &str) -> Option<Vec<u8>> {
        self.held.lock().unwrap().get(&ga.parse().unwrap()).cloned()
    }

    fn stop(self) {
        self.task.abort();
        self.server.shutdown();
    }
}

fn set(address: &str, value: Value) -> Message {
    Message::Set(SetMessage {
        address: address.into(),
        value,
        revision: None,
        lock: false,
        unlock: false,
        ttl: None,
    })
}

#[tokio::test]
async fn a_bus_through_its_ip_interface() {
    let held = Arc::new(Mutex::new(HashMap::new()));
    // 21.5 C in a 2-byte float, and a lamp that is off.
    held.lock()
        .unwrap()
        .insert("1/0/1".parse().unwrap(), vec![0x0C, 0x33]);
    held.lock()
        .unwrap()
        .insert("1/1/1".parse().unwrap(), vec![0]);
    let bus = Bus::bind("127.0.0.1:0", Arc::clone(&held)).await;
    let addr = bus.addr();
    let mut bridge = clasp_industrial::create_bridge(BridgeSpec {
        id: "home".into(),
        protocol: "knx".into(),
        addr: addr.to_string(),
        options: Some(json!({
            "namespace": "/home",
            "writes": true,
            "timeout_ms": 1000,
            "read_gap_ms": 10,
            "points": [
                {"name": "temp", "source": "1/0/1 9.001"},
                {"name": "lamp", "source": "1/1/1", "type": "bool", "access": "readwrite"},
                {"name": "dim", "source": "1/1/2 5.001", "access": "readwrite"},
                {"name": "setpoint", "source": "1/0/2 DPST-9-1", "access": "readwrite", "range": [5, 30]},
                {"name": "motion", "source": "1/2/1 1.002"}
            ]
        })),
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
        seen.until(|s| s.state() == Some("up")
            && s.at("/home/temp") == Some(&Value::Float(21.5))
            && s.at("/home/lamp") == Some(&Value::Bool(false)))
            .await,
        "{:?} {:?}",
        seen.values,
        seen.errors
    );
    // A telegram on the bus.
    bus.write("1/2/1", vec![1], true).await;
    bus.write("1/0/1", vec![0x0C, 0x65], false).await;
    assert!(
        seen.until(|s| s.at("/home/motion") == Some(&Value::Bool(true))
            && s.at("/home/temp") == Some(&Value::Float(22.5)))
            .await,
        "{:?}",
        seen.values
    );
    // Writes go out in their datapoint types, and are published at once.
    bridge
        .send(set("/home/lamp", Value::Bool(true)))
        .await
        .unwrap();
    bridge.send(set("/home/dim", Value::Int(50))).await.unwrap();
    bridge
        .send(set("/home/setpoint", Value::Float(21.0)))
        .await
        .unwrap();
    assert!(
        seen.until(|s| s.at("/home/lamp") == Some(&Value::Bool(true))
            && s.at("/home/dim") == Some(&Value::Float(50.2))
            && s.at("/home/setpoint") == Some(&Value::Float(21.0)))
            .await,
        "{:?}",
        seen.values
    );
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(bus.held("1/1/1"), Some(vec![1]));
    assert_eq!(bus.held("1/1/2"), Some(vec![128]));
    assert_eq!(bus.held("1/0/2"), Some(vec![0x0C, 0x1A]));
    // Outside its range, and to a point only read: refused.
    bridge
        .send(set("/home/setpoint", Value::Float(40.0)))
        .await
        .unwrap();
    bridge
        .send(set("/home/temp", Value::Float(1.0)))
        .await
        .unwrap();
    assert!(
        seen.until(|s| matches!(s.at("/home/_status"), Some(Value::Map(m)) if m.get("refused") == Some(&Value::Int(2))))
            .await,
        "{:?}",
        seen.values
    );
    assert_eq!(bus.held("1/0/2"), Some(vec![0x0C, 0x1A]));

    bridge.stop().await.unwrap();
    bus.stop();
}

#[tokio::test]
async fn over_tcp_an_interface_that_goes_away_comes_back() {
    let held = Arc::new(Mutex::new(HashMap::new()));
    held.lock()
        .unwrap()
        .insert("1/0/1".parse().unwrap(), vec![0x0C, 0x33]);
    let bus = Bus::bind("127.0.0.1:0", Arc::clone(&held)).await;
    let addr = bus.addr();
    let mut bridge = clasp_industrial::create_bridge(BridgeSpec {
        id: "home".into(),
        protocol: "knx".into(),
        addr: addr.to_string(),
        options: Some(json!({
            "namespace": "/home",
            "connection": "tcp",
            "timeout_ms": 1000,
            "points": [{"name": "temp", "source": "1/0/1 9.001"}]
        })),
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
        seen.until(|s| s.state() == Some("up") && s.at("/home/temp") == Some(&Value::Float(21.5)))
            .await,
        "{:?} {:?}",
        seen.values,
        seen.errors
    );
    bus.stop();
    assert!(
        seen.until(|s| s.state() == Some("down")).await,
        "{:?}",
        seen.values
    );
    held.lock()
        .unwrap()
        .insert("1/0/1".parse().unwrap(), vec![0x0C, 0x65]);
    let bus = Bus::bind(&addr.to_string(), Arc::clone(&held)).await;
    assert!(
        seen.until(|s| s.state() == Some("up") && s.at("/home/temp") == Some(&Value::Float(22.5)))
            .await,
        "{:?}",
        seen.values
    );
    bridge.stop().await.unwrap();
    bus.stop();
}

#[test]
fn points_without_a_datapoint_type_are_refused_up_front() {
    let made = clasp_industrial::create_bridge(BridgeSpec {
        id: "home".into(),
        protocol: "knx".into(),
        addr: "127.0.0.1".into(),
        options: Some(json!({"points": [{"name": "temp", "source": "1/0/1"}]})),
        ..Default::default()
    });
    let Err(e) = made else {
        panic!("made a bridge")
    };
    assert!(e.to_string().contains("datapoint type"), "{e}");
}
