//! The MELSEC gateway against a MELSEC PLC in this process: typed values by
//! device, a 32-bit value low word first, strings, a bit of a word, a
//! request refused alone, writes, and a PLC that goes away and comes back.

#![cfg(feature = "melsec")]

use clasp_bridge::{BridgeEvent, BridgeSpec};
use clasp_core::{Message, SetMessage, Value};
use melsec::server::Server;
use melsec::{Device, Series};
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

fn fill(plc: &Server) {
    let f = 21.5f32.to_bits();
    plc.set_words(Device::D, 0, &[f as u16, (f >> 16) as u16]);
    plc.set_words(Device::D, 2, &[(-7i16) as u16]);
    plc.set_words(Device::D, 3, &[0b11]);
    plc.set_words(Device::D, 4, &[100]);
    // "Line 1" two characters to a word, the first in the low byte.
    plc.set_words(Device::D, 10, &[0x694C, 0x656E, 0x3120]);
    plc.set_words(Device::W, 0x1A, &[500]);
    plc.set_bits(Device::X, 0x1F, &[true]);
}

#[tokio::test]
async fn a_melsec_plc_reads_writes_and_comes_back() {
    for (code, frame) in [("binary", "3e"), ("ascii", "4e")] {
        let plc = Server::bind("127.0.0.1:0", Series::Q).await.unwrap();
        fill(&plc);
        let addr = plc.local_addr();
        let mut bridge = clasp_industrial::create_bridge(BridgeSpec {
            id: "cell".into(),
            protocol: "melsec".into(),
            addr: addr.to_string(),
            options: Some(json!({
                "namespace": "/cell",
                "interval_ms": 50,
                "writes": true,
                "timeout_ms": 500,
                "code": code,
                "frame": frame,
                "points": [
                    {"name": "temp", "source": "D0", "type": "float32", "unit": "C"},
                    {"name": "delta", "source": "D2"},
                    {"name": "run", "source": "D3.0", "access": "rw"},
                    {"name": "sp", "source": "D4", "access": "rw"},
                    {"name": "line", "source": "D10", "type": "string", "length": 6,
                     "access": "rw"},
                    {"name": "count", "source": "W1A"},
                    {"name": "lamp", "source": "Y10", "access": "rw"},
                    {"name": "start", "source": "X1F"},
                    {"name": "past", "source": "D65535", "type": "int32"}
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
                && s.at("/cell/_quality/past").is_some()
                && s.state() == Some("up"))
                .await,
            "{code}: {:?} {:?}",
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
        assert!(seen.at("/cell/_quality/temp").is_none());
        match seen.at("/cell/_quality/past") {
            Some(Value::String(why)) => assert!(why.contains("0xC056"), "{why}"),
            other => panic!("{other:?}"),
        }

        for (address, value) in [
            ("/cell/sp", Value::Int(250)),
            ("/cell/run", Value::Bool(false)),
            ("/cell/line", Value::String("Go".into())),
            ("/cell/lamp", Value::Bool(true)),
        ] {
            bridge.send(set(address, value)).await.unwrap();
        }
        assert!(
            seen.until(|s| s.at("/cell/sp") == Some(&Value::Int(250))
                && s.at("/cell/run") == Some(&Value::Bool(false))
                && s.at("/cell/line") == Some(&Value::String("Go".into())))
                .await,
            "{:?} {:?}",
            seen.values,
            seen.errors
        );
        assert_eq!(plc.words(Device::D, 4, 1), [250]);
        assert_eq!(plc.words(Device::D, 3, 1), [0b10], "only bit 0 cleared");
        assert_eq!(plc.words(Device::D, 10, 3), [0x6F47, 0, 0]);
        assert_eq!(plc.bits(Device::Y, 0x10, 1), [true]);
        assert!(seen.errors.is_empty(), "{:?}", seen.errors);

        // The PLC goes away: down, then up again when it is back.
        drop(plc);
        assert!(seen.until(|s| s.state() == Some("down")).await);
        let plc = Server::bind(&addr.to_string(), Series::Q).await.unwrap();
        fill(&plc);
        plc.set_words(Device::W, 0x1A, &[600]);
        assert!(
            seen.until(
                |s| s.state() == Some("up") && s.at("/cell/count") == Some(&Value::Int(600))
            )
            .await
        );
        bridge.stop().await.unwrap();
    }
}

#[tokio::test]
async fn points_that_do_not_fit_their_device_are_refused_before_starting() {
    let refused = |addr: &str, points: serde_json::Value| {
        clasp_industrial::create_bridge(BridgeSpec {
            id: "cell".into(),
            protocol: "melsec".into(),
            addr: addr.into(),
            options: Some(json!({ "points": points })),
            ..Default::default()
        })
        .err()
        .map(|e| e.to_string())
        .unwrap_or_default()
    };
    let at = "127.0.0.1:5000";
    let why = refused(at, json!([{"name": "m", "source": "M0", "type": "int16"}]));
    assert!(why.contains("a bool"), "{why}");
    let why = refused(at, json!([{"name": "x", "source": "X0", "access": "rw"}]));
    assert!(why.contains("cannot be written"), "{why}");
    let why = refused(at, json!([{"name": "d", "source": "D1A"}]));
    assert!(why.contains("decimal"), "{why}");
    let why = refused("127.0.0.1", json!([{"name": "d", "source": "D0"}]));
    assert!(why.contains("port"), "{why}");
}
