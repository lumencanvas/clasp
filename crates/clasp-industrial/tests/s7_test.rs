//! The S7 gateway against an S7 PLC in this process: typed values by S7
//! address, items refused alone, writes of words, bits, strings and
//! peripheral outputs, and a PLC that goes away and comes back.

#![cfg(feature = "s7")]

use clasp_bridge::{BridgeEvent, BridgeSpec};
use clasp_core::{Message, SetMessage, Value};
use s7comm::server::{Memory, Server};
use s7comm::Area;
use serde_json::json;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

const DB1: Area = Area::DataBlock(1);

async fn plc(addr: &str, memory: &Memory) -> (SocketAddr, JoinHandle<std::io::Result<()>>) {
    let server = Server::bind(addr, memory.clone()).await.unwrap();
    (server.local_addr().unwrap(), tokio::spawn(server.run()))
}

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
        match self.values.get("/cell/_status") {
            Some(Value::Map(map)) => match map.get("state") {
                Some(Value::String(s)) => Some(s),
                _ => None,
            },
            _ => None,
        }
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
async fn an_s7_plc_reads_writes_and_comes_back() {
    let memory = Memory::new();
    memory.add_db(1, 64);
    memory.write(DB1, 0, &21.5f32.to_be_bytes()).unwrap();
    memory.write(DB1, 4, &(-7i16).to_be_bytes()).unwrap();
    memory.write(DB1, 6, &[0b11]).unwrap();
    memory.write(DB1, 8, &100i16.to_be_bytes()).unwrap();
    memory
        .write(DB1, 10, &[10, 6, b'L', b'i', b'n', b'e', b' ', b'1'])
        .unwrap();
    memory
        .write(Area::Flags, 20, &500u16.to_be_bytes())
        .unwrap();
    memory.write_bit(Area::Inputs, 0, 0, true).unwrap();
    let (addr, server) = plc("127.0.0.1:0", &memory).await;

    let mut bridge = clasp_industrial::create_bridge(BridgeSpec {
        id: "cell".into(),
        protocol: "s7".into(),
        addr: addr.to_string(),
        options: Some(json!({
            "namespace": "/cell",
            "interval_ms": 50,
            "writes": true,
            "timeout_ms": 500,
            "points": [
                {"name": "temp", "source": "DB1.DBD0", "type": "real", "unit": "C"},
                {"name": "delta", "source": "DB1.DBW4", "type": "int"},
                {"name": "run", "source": "DB1.DBX6.0", "access": "rw"},
                {"name": "sp", "source": "DB1.DBW8", "type": "int", "access": "rw"},
                {"name": "line", "source": "DB1.DBB10", "type": "string", "length": 10,
                 "access": "rw"},
                {"name": "count", "source": "MW20"},
                {"name": "lamp", "source": "Q0.1", "access": "rw"},
                {"name": "start", "source": "I0.0"},
                {"name": "valve", "source": "PQW256", "type": "int", "access": "write"},
                {"name": "gone", "source": "DB9.DBW0", "type": "int"},
                {"name": "past", "source": "DB1.DBW63", "type": "int"}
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
        seen.until(|s| s.at("/cell/temp").is_some()
            && s.at("/cell/_quality/gone").is_some()
            && s.at("/cell/_quality/past").is_some()
            && s.state() == Some("up"))
            .await,
        "{:?} {:?}",
        seen.values,
        seen.errors
    );
    assert_eq!(seen.at("/cell/temp"), Some(&Value::Float(21.5)));
    assert_eq!(seen.at("/cell/delta"), Some(&Value::Int(-7)));
    assert_eq!(seen.at("/cell/run"), Some(&Value::Bool(true)));
    assert_eq!(seen.at("/cell/sp"), Some(&Value::Int(100)));
    assert_eq!(seen.at("/cell/line"), Some(&Value::String("Line 1".into())));
    assert_eq!(seen.at("/cell/count"), Some(&Value::Int(500)));
    assert_eq!(seen.at("/cell/start"), Some(&Value::Bool(true)));
    assert!(seen.at("/cell/valve").is_none(), "only written");
    let quality = |name: &str| match seen.at(&format!("/cell/_quality/{name}")) {
        Some(Value::String(why)) => why.clone(),
        other => panic!("{name}: {other:?}"),
    };
    assert!(
        quality("gone").contains("does not exist"),
        "{}",
        quality("gone")
    );
    assert!(
        quality("past").contains("out of range"),
        "{}",
        quality("past")
    );
    assert!(
        seen.at("/cell/_quality/temp").is_none(),
        "good points cost nothing"
    );

    for (address, value) in [
        ("/cell/sp", Value::Int(250)),
        ("/cell/run", Value::Bool(false)),
        ("/cell/line", Value::String("Go".into())),
        ("/cell/lamp", Value::Bool(true)),
        ("/cell/valve", Value::Int(7)),
    ] {
        bridge.send(set(address, value)).await.unwrap();
    }
    assert!(
        seen.until(|s| s.at("/cell/sp") == Some(&Value::Int(250))
            && s.at("/cell/run") == Some(&Value::Bool(false))
            && s.at("/cell/line") == Some(&Value::String("Go".into()))
            && s.at("/cell/lamp") == Some(&Value::Bool(true)))
            .await,
        "{:?} {:?}",
        seen.values,
        seen.errors
    );
    assert_eq!(memory.read(DB1, 8, 2).unwrap(), 250i16.to_be_bytes());
    assert_eq!(
        memory.read(DB1, 6, 1).unwrap(),
        [0b10],
        "only bit 0 cleared"
    );
    assert_eq!(
        memory.read(DB1, 10, 4).unwrap(),
        [10, 2, b'G', b'o'],
        "the STRING's longest length is the PLC's"
    );
    assert!(memory.read_bit(Area::Outputs, 0, 1).unwrap());
    assert_eq!(memory.read(Area::Outputs, 256, 2).unwrap(), [0, 7]);
    assert!(seen.errors.is_empty(), "{:?}", seen.errors);

    // The PLC goes away: down, then up again when it is back.
    server.abort();
    let _ = server.await;
    assert!(seen.until(|s| s.state() == Some("down")).await);
    memory
        .write(Area::Flags, 20, &600u16.to_be_bytes())
        .unwrap();
    let (_, server) = plc(&addr.to_string(), &memory).await;
    assert!(
        seen.until(|s| s.state() == Some("up") && s.at("/cell/count") == Some(&Value::Int(600)))
            .await
    );
    bridge.stop().await.unwrap();
    server.abort();
}

#[tokio::test]
async fn points_that_do_not_fit_their_address_are_refused_before_starting() {
    let refused = |points: serde_json::Value| {
        clasp_industrial::create_bridge(BridgeSpec {
            id: "cell".into(),
            protocol: "s7".into(),
            addr: "127.0.0.1".into(),
            options: Some(json!({ "points": points })),
            ..Default::default()
        })
        .err()
        .map(|e| e.to_string())
        .unwrap_or_default()
    };
    let why = refused(json!([{"name": "t", "source": "DB1.DBW0", "type": "real"}]));
    assert!(why.contains("DB1.DBD0"), "{why}");
    let why = refused(json!([{"name": "q", "source": "PQW0", "type": "int"}]));
    assert!(why.contains("can only be written"), "{why}");
    let why = refused(json!([{"name": "i", "source": "IW0", "type": "int", "access": "rw"}]));
    assert!(why.contains("cannot be written"), "{why}");
    let why = refused(json!([{"name": "x", "source": "DB1.DBQ0"}]));
    assert!(why.contains("DB1.DBQ0"), "{why}");
}
