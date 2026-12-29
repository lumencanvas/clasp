//! The FINS gateway against an Omron PLC in this process: typed values by
//! area, a 32-bit value low word first, strings, a bit of a word, a
//! timer's flag, a request refused alone, writes, and a PLC that goes away
//! and comes back.

#![cfg(feature = "fins")]

use clasp_bridge::{BridgeEvent, BridgeSpec};
use clasp_core::{Message, SetMessage, Value};
use fins::server::Server;
use fins::Area;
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
    plc.set_words(Area::Dm, 0, &[f as u16, (f >> 16) as u16]);
    plc.set_words(Area::Dm, 2, &[(-7i16) as u16]);
    plc.set_words(Area::Dm, 3, &[0b11]);
    plc.set_words(Area::Dm, 4, &[100]);
    // "Line 1" two characters to a word, the first in the high byte.
    plc.set_words(Area::Dm, 10, &[0x4C69, 0x6E65, 0x2031]);
    plc.set_words(Area::Holding, 26, &[500]);
    plc.set_words(Area::Em(1), 7, &[77]);
    plc.set_bits(Area::Timer, 5, 0, &[true]);
    plc.set_words(Area::Timer, 5, &[0x0120]);
}

#[tokio::test]
async fn an_omron_plc_reads_writes_and_comes_back() {
    for transport in ["udp", "tcp"] {
        let plc = Server::bind("127.0.0.1:0").await.unwrap();
        fill(&plc);
        let addr = plc.local_addr();
        let mut bridge = clasp_industrial::create_bridge(BridgeSpec {
            id: "cell".into(),
            protocol: "fins".into(),
            addr: addr.to_string(),
            options: Some(json!({
                "namespace": "/cell",
                "interval_ms": 50,
                "writes": true,
                "timeout_ms": 500,
                "transport": transport,
                "points": [
                    {"name": "temp", "source": "D0", "type": "float32", "unit": "C"},
                    {"name": "delta", "source": "D2"},
                    {"name": "run", "source": "D3.00", "access": "rw"},
                    {"name": "sp", "source": "D4", "access": "rw"},
                    {"name": "line", "source": "D10", "type": "string", "length": 6,
                     "access": "rw"},
                    {"name": "count", "source": "H26"},
                    {"name": "bank", "source": "E1_7"},
                    {"name": "done", "source": "T5", "type": "bool"},
                    {"name": "left", "source": "T5", "type": "bcd16"},
                    {"name": "lamp", "source": "W10.03", "access": "rw"},
                    {"name": "past", "source": "D32767", "type": "int32"}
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
            "{transport}: {:?} {:?}",
            seen.values,
            seen.errors
        );
        assert_eq!(seen.at("/cell/temp"), Some(&Value::Float(21.5)));
        assert_eq!(seen.at("/cell/delta"), Some(&Value::Int(-7)));
        assert_eq!(seen.at("/cell/run"), Some(&Value::Bool(true)));
        assert_eq!(seen.at("/cell/sp"), Some(&Value::Int(100)));
        assert_eq!(seen.at("/cell/line"), Some(&Value::String("Line 1".into())));
        assert_eq!(seen.at("/cell/count"), Some(&Value::Int(500)));
        assert_eq!(seen.at("/cell/bank"), Some(&Value::Int(77)));
        assert_eq!(seen.at("/cell/done"), Some(&Value::Bool(true)));
        assert_eq!(seen.at("/cell/left"), Some(&Value::Int(120)));
        assert!(seen.at("/cell/_quality/temp").is_none());
        match seen.at("/cell/_quality/past") {
            Some(Value::String(why)) => assert!(why.contains("0x1104"), "{why}"),
            other => panic!("{other:?}"),
        }

        plc.set_words(Area::Work, 10, &[0xFFF7]);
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
                && s.at("/cell/line") == Some(&Value::String("Go".into()))
                && s.at("/cell/lamp") == Some(&Value::Bool(true)))
                .await,
            "{:?} {:?}",
            seen.values,
            seen.errors
        );
        assert_eq!(plc.words(Area::Dm, 4, 1), [250]);
        assert_eq!(plc.words(Area::Dm, 3, 1), [0b10], "only bit 0 cleared");
        assert_eq!(plc.words(Area::Dm, 10, 3), [0x476F, 0, 0]);
        assert_eq!(plc.words(Area::Work, 10, 1), [0xFFFF], "only bit 3 set");
        assert!(seen.errors.is_empty(), "{:?}", seen.errors);

        // The PLC goes away: down, then up again when it is back.
        drop(plc);
        assert!(seen.until(|s| s.state() == Some("down")).await);
        let plc = Server::bind(&addr.to_string()).await.unwrap();
        fill(&plc);
        plc.set_words(Area::Holding, 26, &[600]);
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
async fn points_that_do_not_fit_their_area_are_refused_before_starting() {
    let refused = |points: serde_json::Value| {
        clasp_industrial::create_bridge(BridgeSpec {
            id: "cell".into(),
            protocol: "fins".into(),
            addr: "127.0.0.1".into(),
            options: Some(json!({ "points": points })),
            ..Default::default()
        })
        .err()
        .map(|e| e.to_string())
        .unwrap_or_default()
    };
    let why = refused(json!([{"name": "w", "source": "W0.01", "type": "int16"}]));
    assert!(why.contains("a bool"), "{why}");
    let why = refused(json!([{"name": "t", "source": "T5", "type": "bool", "access": "rw"}]));
    assert!(why.contains("cannot be written"), "{why}");
    let why = refused(json!([{"name": "a", "source": "A100", "access": "rw"}]));
    assert!(why.contains("cannot be written"), "{why}");
    let why = refused(json!([{"name": "d", "source": "D1A"}]));
    assert!(why.contains("decimal"), "{why}");
}
