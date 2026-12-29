//! The IEC 104 gateway against the iec60870 crate's outstation: a
//! general interrogation on connect, spontaneous changes with their
//! quality, a select-before-operate breaker command whose feedback comes
//! back as its position, a float set point, a refused command, and an
//! outstation that goes away and comes back.

#![cfg(feature = "iec104")]

use clasp_bridge::{BridgeEvent, BridgeSpec};
use clasp_core::{Message, SetMessage, Value};
use iec60870::prelude::*;
use iec60870::station::CommandMode;
use iec60870::types::BinaryCounterReading;
use iec60870::{Server, ServerHandle};
use serde_json::json;
use std::collections::HashMap;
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
        match self.values.get("/grid/_status") {
            Some(Value::Map(map)) => match map.get("state") {
                Some(Value::String(s)) => Some(s),
                _ => None,
            },
            _ => None,
        }
    }
}

const CA: CommonAddress = CommonAddress(1);

/// An outstation with a breaker (position 100, command 5000 by select
/// before operate), a temperature (200) and a set point (6000, direct).
fn outstation(addr: &str, commands: Arc<Mutex<Vec<String>>>) -> ServerHandle {
    let mut db = Database::new();
    db.insert(CA, Ioa(100), false);
    db.insert(CA, Ioa(200), 21.5f32);
    db.insert(CA, Ioa(400), BinaryCounterReading::new(1234));
    db.command(CA, Ioa(5000), CommandKind::Single);
    db.command(CA, Ioa(6000), CommandKind::Float)
        .mode(CommandMode::Direct);
    let server = Server::bind(addr, db).expect("bind");
    let breaker = server.handle();
    server
        .spawn(move |cmd: &CommandRequest| {
            commands
                .lock()
                .unwrap()
                .push(format!("{} {:?}", cmd.ioa, cmd.command));
            match cmd.command {
                Command::Single(c) => {
                    let _ = breaker.update(CA, Ioa(100), c.state());
                    Decision::Accept
                }
                Command::Float(c) if c.value > 100.0 => Decision::Refuse,
                _ => Decision::Accept,
            }
        })
        .expect("spawn")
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

fn spec(addr: String) -> BridgeSpec {
    BridgeSpec {
        id: "grid".into(),
        protocol: "iec104".into(),
        addr,
        options: Some(json!({
            "namespace": "/grid",
            "writes": true,
            "timeout_ms": 2000,
            "points": [
                {"name": "breaker", "source": "100"},
                {"name": "temp", "source": "1/200", "unit": "C"},
                {"name": "energy", "source": "400"},
                {"name": "close", "source": "5000 single sbo", "access": "write"},
                {"name": "close_direct", "source": "5000 single", "access": "write"},
                {"name": "limit", "source": "6000 float", "access": "write"}
            ]
        })),
        ..Default::default()
    }
}

fn status(seen: &Seen, key: &str) -> Option<Value> {
    match seen.at("/grid/_status") {
        Some(Value::Map(m)) => m.get(key).cloned(),
        _ => None,
    }
}

#[tokio::test]
async fn a_station_interrogated_watched_and_commanded() {
    let commands = Arc::new(Mutex::new(Vec::new()));
    let station = outstation("127.0.0.1:0", Arc::clone(&commands));
    let mut bridge =
        clasp_industrial::create_bridge(spec(station.local_addr().to_string())).unwrap();
    let mut seen = Seen {
        events: bridge.start().await.unwrap(),
        values: HashMap::new(),
        errors: Vec::new(),
    };
    assert!(
        seen.until(|s| s.state() == Some("up")
            && s.at("/grid/breaker") == Some(&Value::Bool(false))
            && s.at("/grid/temp") == Some(&Value::Float(21.5))
            && s.at("/grid/energy") == Some(&Value::Int(1234)))
            .await,
        "{:?} {:?}",
        seen.values,
        seen.errors
    );
    // A spontaneous change.
    station.update(CA, Ioa(200), 23.25f32).unwrap();
    assert!(
        seen.until(|s| s.at("/grid/temp") == Some(&Value::Float(23.25)))
            .await
    );
    // The breaker closes by select before operate; its position follows.
    bridge
        .send(set("/grid/close", Value::Bool(true)))
        .await
        .unwrap();
    assert!(
        seen.until(|s| s.at("/grid/breaker") == Some(&Value::Bool(true)))
            .await,
        "{:?}",
        seen.values
    );
    // A set point, and one the station refuses.
    bridge
        .send(set("/grid/limit", Value::Float(42.5)))
        .await
        .unwrap();
    assert!(
        seen.until(|s| status(s, "writes") == Some(Value::Int(2)))
            .await,
        "{:?}",
        seen.values
    );
    bridge
        .send(set("/grid/limit", Value::Float(500.0)))
        .await
        .unwrap();
    // A direct command to a point the station operates only by select.
    bridge
        .send(set("/grid/close_direct", Value::Bool(false)))
        .await
        .unwrap();
    assert!(
        seen.until(|s| status(s, "refused") == Some(Value::Int(2)))
            .await,
        "{:?}",
        seen.values
    );
    let sent = commands.lock().unwrap().clone();
    assert_eq!(sent.len(), 3, "{sent:?}");
    assert!(sent[0].starts_with("5000 Single"), "{sent:?}");
    assert!(sent[1].starts_with("6000 Float"), "{sent:?}");
    station.shutdown();
}

#[tokio::test]
async fn an_outstation_that_goes_away_comes_back() {
    let commands = Arc::new(Mutex::new(Vec::new()));
    let station = outstation("127.0.0.1:0", Arc::clone(&commands));
    let addr = station.local_addr();
    let mut bridge = clasp_industrial::create_bridge(spec(addr.to_string())).unwrap();
    let mut seen = Seen {
        events: bridge.start().await.unwrap(),
        values: HashMap::new(),
        errors: Vec::new(),
    };
    assert!(seen.until(|s| s.state() == Some("up")).await);
    station.shutdown();
    assert!(
        seen.until(|s| s.state() == Some("down")).await,
        "{:?}",
        seen.values
    );
    tokio::time::sleep(Duration::from_millis(300)).await;
    let again = outstation(&addr.to_string(), commands);
    again.update(CA, Ioa(200), 30.0f32).unwrap();
    assert!(
        seen.until(|s| s.state() == Some("up") && s.at("/grid/temp") == Some(&Value::Float(30.0)))
            .await,
        "{:?} {:?}",
        seen.values,
        seen.errors
    );
    again.shutdown();
}
