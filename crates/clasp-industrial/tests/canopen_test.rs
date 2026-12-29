//! The CANopen gateway against a simulated bus behind an slcan adapter on
//! TCP (see canopen_support): objects read with SDO, expedited and
//! segmented; objects a PDO carries taken from it; node states from
//! heartbeats; nodes that do not answer; writes, NMT commands, SYNC and
//! emergencies; EDS names and types; a node that reboots; and looking
//! through the bus.

#![cfg(feature = "can")]

#[path = "canopen_support/mod.rs"]
mod sim;

use clasp_bridge::{Bridge, BridgeEvent, BridgeSpec};
use clasp_core::{Message, SetMessage, Value};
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

    fn at(&self, point: &str) -> Option<&Value> {
        self.values.get(&format!("/co/{point}"))
    }

    fn text(&self, point: &str) -> Option<&str> {
        match self.at(point) {
            Some(Value::String(s)) => Some(s),
            _ => None,
        }
    }

    /// Why a point is bad, from its quality.
    fn why(&self, point: &str) -> Option<String> {
        match self.values.get(&format!("/co/_quality/{point}")) {
            Some(Value::Map(m)) => match m.get("why") {
                Some(Value::String(s)) => Some(s.clone()),
                _ => None,
            },
            Some(Value::String(s)) => Some(s.clone()),
            _ => None,
        }
    }

    fn field(&self, point: &str, key: &str) -> Option<Value> {
        match self.at(point) {
            Some(Value::Map(m)) => m.get(key).cloned(),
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

async fn bridge(addr: &str, options: serde_json::Value) -> (Box<dyn Bridge>, Seen) {
    let mut options = options;
    options["namespace"] = json!("/co");
    let mut bridge = clasp_industrial::create_bridge(BridgeSpec {
        id: "co".into(),
        protocol: "canopen".into(),
        addr: format!("tcp://{addr}"),
        options: Some(options),
        ..Default::default()
    })
    .unwrap();
    let seen = Seen {
        events: bridge.start().await.unwrap(),
        values: HashMap::new(),
        errors: Vec::new(),
    };
    (bridge, seen)
}

#[tokio::test]
async fn objects_by_sdo_and_by_pdo() {
    let (addr, bus, task) = sim::start().await;
    let (_bridge, mut seen) = bridge(
        &addr,
        json!({"interval_ms": 300, "points": [
            {"name": "inputs", "source": "5 6000.1"},
            {"name": "temp", "source": "5 6401.1", "type": "int16", "scale": {"gain": 0.1}},
            {"name": "cold", "source": "5 6401.2", "type": "int16"},
            {"name": "uptime", "source": "5 2000"},
            {"name": "name", "source": "5 1008", "type": "string"},
            {"name": "volts", "source": "5 2001", "type": "float32"},
            {"name": "io_state", "source": "5 state"},
            {"name": "drive_state", "source": "6 state"},
            {"name": "statusword", "source": "6 6041"},
            {"name": "nobody", "source": "9 1000"},
            {"name": "absent", "source": "5 3000"},
        ]}),
    )
    .await;
    assert!(
        seen.until(|s| s.text("name") == Some("SIM-IO 8")
            && s.at("inputs") == Some(&Value::Int(0))
            && s.at("cold") == Some(&Value::Int(-40))
            && s.at("statusword") == Some(&Value::Int(0x0250))
            && s.text("io_state") == Some("operational")
            && s.at("volts")
                .and_then(Value::as_f64)
                .is_some_and(|v| (v - 24.1).abs() < 1e-4)
            && s.at("temp")
                .and_then(Value::as_f64)
                .is_some_and(|v| (21.4..=22.0).contains(&v)))
            .await,
        "{:?} {:?}",
        seen.values,
        seen.errors
    );
    assert!(
        seen.until(|s| s
            .why("nobody")
            .is_some_and(|w| w.contains("node 9 does not answer"))
            && s.why("absent")
                .is_some_and(|w| w.contains("does not exist"))
            && s.why("drive_state")
                .is_some_and(|w| w.contains("no heartbeat")))
            .await,
        "{:?}",
        seen.values
    );
    // The uptime counts on, read with SDO each poll.
    let first = seen.at("uptime").and_then(Value::as_i64).unwrap();
    assert!(
        seen.until(|s| s.at("uptime").and_then(Value::as_i64) > Some(first))
            .await
    );
    // Its PDO comes every 100 ms, so after the first poll 6000.1 is not
    // read with SDO again; 2000 is.
    tokio::time::sleep(Duration::from_millis(900)).await;
    {
        let bus = bus.lock().unwrap();
        let reads = |i: u16, s: u8| bus.uploads.iter().filter(|u| **u == (5, i, s)).count();
        assert_eq!(reads(0x6000, 1), 1, "{:?}", bus.uploads);
        assert!(reads(0x2000, 0) >= 3);
        // Its mapping was read once; node 6's too, PDO 2 to 4 not in use.
        assert_eq!(reads(0x1A00, 1), 1);
        assert_eq!(
            bus.uploads
                .iter()
                .filter(|u| u.0 == 6 && u.1 == 0x1A01)
                .count(),
            0
        );
        // Nothing was started or synced unasked.
        assert!(!bus
            .heard
            .iter()
            .any(|l| l.starts_with("t000") || l.starts_with("t080")));
    }
    task.abort();
}

#[tokio::test]
async fn writes_start_sync_and_emergencies() {
    let (addr, bus, task) = sim::start().await;
    let (bridge, mut seen) = bridge(
        &addr,
        json!({"interval_ms": 500, "writes": true, "start": true, "sync_ms": 50, "points": [
            {"name": "inputs", "source": "5 6000.1"},
            {"name": "outputs", "source": "5 6200.1", "type": "uint8", "access": "readwrite"},
            {"name": "analog_out", "source": "5 6411.1", "type": "int16", "access": "readwrite"},
            {"name": "location", "source": "5 2002", "type": "string", "access": "readwrite"},
            {"name": "statusword_rw", "source": "6 6041", "type": "uint16", "access": "readwrite"},
            {"name": "control", "source": "6 6040", "type": "uint16", "access": "write"},
            {"name": "target", "source": "6 60FF", "type": "int32", "access": "write"},
            {"name": "status", "source": "6 6041"},
            {"name": "position", "source": "6 6064", "type": "int32"},
            {"name": "io_state", "source": "5 state", "access": "readwrite"},
            {"name": "alarm", "source": "5 emcy"},
        ]}),
    )
    .await;
    assert!(
        seen.until(
            |s| s.at("inputs") == Some(&Value::Int(0)) && s.text("location") == Some("Plant room")
        )
        .await,
        "{:?} {:?}",
        seen.values,
        seen.errors
    );
    // Node 6 was started, and its PDO comes on SYNC.
    assert!(bus
        .lock()
        .unwrap()
        .heard
        .iter()
        .any(|l| l == "t000201060" || l == "t0002010600" || l.starts_with("t00020106")));
    assert!(
        seen.until(|_| bus
            .lock()
            .unwrap()
            .heard
            .iter()
            .filter(|l| l.starts_with("t0800"))
            .count()
            >= 3)
            .await
    );
    bridge
        .send(set("/co/outputs", Value::Int(0x55)))
        .await
        .unwrap();
    assert!(
        seen.until(|s| s.at("inputs") == Some(&Value::Int(0x55)))
            .await,
        "{:?}",
        seen.errors
    );
    // A string, segmented both ways.
    bridge
        .send(set(
            "/co/location",
            Value::String("Pump room 2, west".into()),
        ))
        .await
        .unwrap();
    assert!(
        seen.until(|s| s.text("location") == Some("Pump room 2, west"))
            .await
    );
    // Over 1000, the module sends an emergency; back under, it clears it.
    bridge
        .send(set("/co/analog_out", Value::Int(1500)))
        .await
        .unwrap();
    assert!(
        seen.until(|s| s.field("alarm", "code") == Some(Value::Int(0x2310)))
            .await,
        "{:?}",
        seen.values
    );
    assert_eq!(
        seen.field("alarm", "text"),
        Some(Value::String("current".into()))
    );
    bridge
        .send(set("/co/analog_out", Value::Int(10)))
        .await
        .unwrap();
    assert!(
        seen.until(|s| s.field("alarm", "active") == Some(Value::Bool(false)))
            .await
    );
    // The drive: enabled, with a target velocity, it moves.
    bridge
        .send(set("/co/target", Value::Int(2000)))
        .await
        .unwrap();
    bridge
        .send(set("/co/control", Value::Int(0x0F)))
        .await
        .unwrap();
    assert!(
        seen.until(|s| s.at("status") == Some(&Value::Int(0x0237))
            && s.at("position").and_then(Value::as_i64) > Some(100))
            .await,
        "{:?} {:?}",
        seen.values,
        seen.errors
    );
    // The node refuses a write to a read only object, and says why.
    bridge
        .send(set("/co/statusword_rw", Value::Int(1)))
        .await
        .unwrap();
    assert!(
        seen.until(|s| s.errors.iter().any(|e| e.contains("read only")))
            .await,
        "{:?}",
        seen.errors
    );
    // Stopped, the module still beats but answers no SDO.
    bridge
        .send(set("/co/io_state", Value::String("stopped".into())))
        .await
        .unwrap();
    assert!(seen.until(|s| s.text("io_state") == Some("stopped")).await);
    assert!(
        seen.until(|s| s.why("location").is_some_and(|w| w.contains("stopped")))
            .await,
        "{:?}",
        seen.values
    );
    // Reset, it boots, and is started again.
    bridge
        .send(set("/co/io_state", Value::String("reset".into())))
        .await
        .unwrap();
    assert!(
        seen.until(
            |s| s.text("io_state") == Some("operational") && s.at("inputs") == Some(&Value::Int(0))
        )
        .await,
        "{:?}",
        seen.values
    );
    task.abort();
}

#[tokio::test]
async fn heartbeats_lost_and_found() {
    let (addr, bus, task) = sim::start().await;
    let (_bridge, mut seen) = bridge(
        &addr,
        json!({"interval_ms": 200, "points": [
            {"name": "io_state", "source": "5 state"},
            {"name": "uptime", "source": "5 2000"},
        ]}),
    )
    .await;
    assert!(
        seen.until(|s| s.text("io_state") == Some("operational"))
            .await
    );
    bus.lock().unwrap().node(5).gone = true;
    assert!(
        seen.until(|s| s
            .why("io_state")
            .is_some_and(|w| w.contains("no heartbeat for 600 ms"))
            && s.why("uptime")
                .is_some_and(|w| w.contains("node 5 does not answer")))
            .await,
        "{:?}",
        seen.values
    );
    bus.lock().unwrap().node(5).gone = false;
    assert!(
        seen.until(|s| s.why("io_state").is_none() && s.why("uptime").is_none())
            .await,
        "{:?}",
        seen.values
    );
    task.abort();
}

#[tokio::test]
async fn eds_names_and_types() {
    let (addr, _bus, task) = sim::start().await;
    let (_bridge, mut seen) = bridge(
        &addr,
        json!({"eds": {"5": sim::EDS_IO}, "points": [
            {"name": "cold", "source": "5 Read analog input 16 bit Input 2"},
            {"name": "volts", "source": "5 Supply voltage"},
            {"name": "where", "source": "5 location"},
        ]}),
    )
    .await;
    assert!(
        seen.until(|s| s.at("cold") == Some(&Value::Int(-40))
            && s.text("where") == Some("Plant room")
            && s.at("volts")
                .and_then(Value::as_f64)
                .is_some_and(|v| (v - 24.1).abs() < 1e-4))
            .await,
        "{:?} {:?}",
        seen.values,
        seen.errors
    );
    task.abort();
    // The EDS file says what cannot be written, before anything connects.
    let refused = clasp_industrial::create_bridge(BridgeSpec {
        id: "co".into(),
        protocol: "canopen".into(),
        addr: format!("tcp://{addr}"),
        options: Some(json!({"eds": sim::EDS_IO, "writes": true, "points": [
            {"name": "x", "source": "5 Inputs 1 to 8", "access": "readwrite"},
        ]})),
        ..Default::default()
    });
    let Err(e) = refused else {
        panic!("a read only object taken for writing");
    };
    assert!(e.to_string().contains("read only"), "{e}");
}

#[tokio::test]
async fn browse_finds_nodes_and_their_objects() {
    let (addr, _bus, task) = sim::start().await;
    let spec = |options: serde_json::Value| BridgeSpec {
        id: "co".into(),
        protocol: "canopen".into(),
        addr: format!("tcp://{addr}"),
        options: Some(options),
        ..Default::default()
    };
    assert!(clasp_industrial::browses("canopen"));
    let top = clasp_industrial::browse(&spec(json!({})), None)
        .await
        .unwrap();
    let nodes: Vec<_> = top
        .found
        .iter()
        .map(|f| (f.source.as_str(), f.label.as_deref()))
        .collect();
    assert_eq!(
        nodes,
        vec![("5", Some("SIM-IO 8")), ("6", Some("SIM-DRIVE"))]
    );
    let io = &top.found[0];
    assert!(io.opens);
    let said = io.description.as_deref().unwrap();
    assert!(
        said.contains("operational") && said.contains("I/O module (CiA 401)"),
        "{said}"
    );
    // Without an EDS: identity, and what the PDOs carry.
    let node = clasp_industrial::browse(&spec(json!({})), Some("5"))
        .await
        .unwrap();
    let by = |source: &str| node.found.iter().find(|f| f.source == source);
    assert_eq!(
        by("5 state").unwrap().value,
        Some(Value::String("operational".into()))
    );
    assert_eq!(
        by("5 1008").unwrap().value,
        Some(Value::String("SIM-IO 8".into()))
    );
    assert_eq!(by("5 1018.4").unwrap().value, Some(Value::Int(12345)));
    assert_eq!(by("5 6401.2").unwrap().value, Some(Value::Int(65496)));
    assert!(by("5 eds").is_some_and(|f| !f.opens));
    // With it: every object, named and typed.
    let node = clasp_industrial::browse(&spec(json!({"eds": sim::EDS_IO})), Some("5"))
        .await
        .unwrap();
    let cold = node.found.iter().find(|f| f.source == "5 6401.2").unwrap();
    assert_eq!(
        cold.label.as_deref(),
        Some("Read analog input 16 bit Input 2")
    );
    assert_eq!(cold.value, Some(Value::Int(-40)));
    assert_eq!(cold.kind, Some("int16"));
    let place = node.found.iter().find(|f| f.source == "5 2002").unwrap();
    assert!(place.writable);
    assert_eq!(place.value, Some(Value::String("Plant room".into())));
    let csv = clasp_industrial::points_csv(&node.found);
    assert!(
        csv.contains("5_read_analog_input_16_bit_input_2,5 6401.2,int16"),
        "{csv}"
    );
    // Node 6 waits in pre-operational, and sends no heartbeat.
    let drive = clasp_industrial::browse(&spec(json!({})), Some("6"))
        .await
        .unwrap();
    assert_eq!(drive.found[0].value, None);
    assert!(drive.found.iter().any(|f| f.source == "6 6064"));
    assert!(clasp_industrial::browse(&spec(json!({})), Some("9"))
        .await
        .unwrap_err()
        .contains("node 9 does not answer"));
    task.abort();
}
