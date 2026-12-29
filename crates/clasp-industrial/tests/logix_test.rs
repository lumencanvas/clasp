//! The Logix gateway against a Logix controller in this process: tags by
//! name, typed by the controller, strings, members and bits, refusals
//! alone, writes in the tag's own type, browsing, and a controller that
//! goes away and comes back.

#![cfg(feature = "logix")]

use clasp_bridge::{BridgeEvent, BridgeSpec};
use clasp_core::{Message, SetMessage, Value};
use enip::server::{Controller, Server, Udt};
use enip::{Type, Value as Tag};
use serde_json::json;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

async fn serve(addr: &str, plc: &Controller) -> (SocketAddr, JoinHandle<()>) {
    let server = Server::bind(addr, plc.clone()).await.unwrap();
    (server.local_addr().unwrap(), tokio::spawn(server.run()))
}

fn line() -> Controller {
    let plc = Controller::new();
    plc.add("Speed", Tag::Real(1450.5)).unwrap();
    plc.add("Count", Tag::Dint(41)).unwrap();
    plc.add("Run", Tag::Bool(false)).unwrap();
    plc.add("Flags", Tag::Dint(0b1)).unwrap();
    plc.add("Limit", Tag::Real(90.0)).unwrap();
    plc.read_only("Limit").unwrap();
    plc.add("Program:Main.Step", Tag::Int(3)).unwrap();
    plc.add_string("Recipe", "Line 1").unwrap();
    plc.add_array("Grid", Type::Dint, &[3, 4]).unwrap();
    plc.set("Grid[1,2]", Tag::Dint(12)).unwrap();
    let motor = Udt::new("Motor")
        .member("Amps", Type::Real)
        .member("Running", Type::Bool)
        .string("Name", 20)
        .array("History", Type::Int, 5);
    plc.add_udt("Pump", &motor).unwrap();
    plc.set("Pump.Amps", Tag::Real(3.5)).unwrap();
    plc.set_string("Pump.Name", "Feed").unwrap();
    plc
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

    fn quality(&self, name: &str) -> String {
        match self.at(&format!("/cell/_quality/{name}")) {
            Some(Value::String(why)) => why.clone(),
            other => panic!("{name}: {other:?}"),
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

fn spec(addr: &str, options: serde_json::Value) -> BridgeSpec {
    BridgeSpec {
        id: "cell".into(),
        protocol: "logix".into(),
        addr: addr.into(),
        options: Some(options),
        ..Default::default()
    }
}

#[tokio::test]
async fn a_logix_controller_reads_writes_and_comes_back() {
    let plc = line();
    let (addr, server) = serve("127.0.0.1:0", &plc).await;
    let mut bridge = clasp_industrial::create_bridge(spec(
        &addr.to_string(),
        json!({
            "namespace": "/cell",
            "interval_ms": 50,
            "writes": true,
            "timeout_ms": 500,
            "points": [
                {"name": "speed", "source": "Speed", "unit": "rpm"},
                {"name": "count", "source": "Count"},
                {"name": "run", "source": "Run", "access": "rw"},
                {"name": "flag", "source": "Flags.3", "access": "rw"},
                {"name": "first", "source": "Flags.0"},
                {"name": "limit", "source": "Limit", "access": "rw"},
                {"name": "step", "source": "Program:Main.Step", "access": "rw"},
                {"name": "recipe", "source": "Recipe", "access": "rw"},
                {"name": "grid", "source": "Grid[1,2]"},
                {"name": "amps", "source": "Pump.Amps"},
                {"name": "running", "source": "Pump.Running", "access": "rw"},
                {"name": "pump", "source": "Pump.Name", "type": "string", "access": "rw"},
                {"name": "hist", "source": "Pump.History[2]", "access": "rw"},
                {"name": "gone", "source": "Nothing"},
                {"name": "whole", "source": "Pump"}
            ]
        }),
    ))
    .unwrap();
    let events = bridge.start().await.unwrap();
    let mut seen = Seen {
        events,
        values: HashMap::new(),
        errors: Vec::new(),
    };
    assert!(
        seen.until(|s| s.at("/cell/speed").is_some()
            && s.at("/cell/_quality/gone").is_some()
            && s.at("/cell/_quality/whole").is_some()
            && s.state() == Some("up"))
            .await,
        "{:?} {:?}",
        seen.values,
        seen.errors
    );
    assert_eq!(seen.at("/cell/speed"), Some(&Value::Float(1450.5)));
    assert_eq!(seen.at("/cell/count"), Some(&Value::Int(41)));
    assert_eq!(seen.at("/cell/run"), Some(&Value::Bool(false)));
    assert_eq!(seen.at("/cell/flag"), Some(&Value::Bool(false)));
    assert_eq!(seen.at("/cell/first"), Some(&Value::Bool(true)));
    assert_eq!(seen.at("/cell/step"), Some(&Value::Int(3)));
    assert_eq!(
        seen.at("/cell/recipe"),
        Some(&Value::String("Line 1".into()))
    );
    assert_eq!(seen.at("/cell/grid"), Some(&Value::Int(12)));
    assert_eq!(seen.at("/cell/amps"), Some(&Value::Float(3.5)));
    assert_eq!(seen.at("/cell/pump"), Some(&Value::String("Feed".into())));
    assert!(
        seen.quality("gone").contains("no such tag"),
        "{}",
        seen.quality("gone")
    );
    assert!(
        seen.quality("whole").contains("Tag.Member"),
        "{}",
        seen.quality("whole")
    );
    assert!(seen.at("/cell/_quality/speed").is_none());

    for (address, value) in [
        ("/cell/run", Value::Bool(true)),
        ("/cell/flag", Value::Bool(true)),
        ("/cell/step", Value::Int(9)),
        ("/cell/recipe", Value::String("Line 2".into())),
        ("/cell/running", Value::Int(1)),
        ("/cell/pump", Value::String("Spare".into())),
        ("/cell/hist", Value::Float(-4.0)),
    ] {
        bridge.send(set(address, value)).await.unwrap();
    }
    assert!(
        seen.until(|s| s.at("/cell/run") == Some(&Value::Bool(true))
            && s.at("/cell/flag") == Some(&Value::Bool(true))
            && s.at("/cell/step") == Some(&Value::Int(9))
            && s.at("/cell/recipe") == Some(&Value::String("Line 2".into()))
            && s.at("/cell/pump") == Some(&Value::String("Spare".into())))
            .await,
        "{:?} {:?}",
        seen.values,
        seen.errors
    );
    assert_eq!(plc.get("Flags"), Some(Tag::Dint(0b1001)), "only bit 3 set");
    assert_eq!(plc.get("Pump.Running"), Some(Tag::Bool(true)));
    assert_eq!(plc.get("Pump.History[2]"), Some(Tag::Int(-4)));
    assert_eq!(plc.get("Program:Main.Step"), Some(Tag::Int(9)));
    assert!(seen.errors.is_empty(), "{:?}", seen.errors);

    // A read-only tag refuses, and keeps its value.
    bridge
        .send(set("/cell/limit", Value::Float(1.0)))
        .await
        .unwrap();
    assert!(seen.until(|s| !s.errors.is_empty()).await);
    assert!(
        seen.errors[0].contains("External Access"),
        "{:?}",
        seen.errors
    );
    assert_eq!(plc.get("Limit"), Some(Tag::Real(90.0)));
    // A value the tag's type cannot hold is refused before it is sent.
    bridge
        .send(set("/cell/step", Value::Int(70_000)))
        .await
        .unwrap();
    assert!(seen.until(|s| s.errors.len() > 1).await);
    assert!(seen.errors[1].contains("32767"), "{:?}", seen.errors);

    // The controller goes away: down, then up again when it is back.
    server.abort();
    let _ = server.await;
    assert!(seen.until(|s| s.state() == Some("down")).await);
    plc.set("Count", Tag::Dint(42)).unwrap();
    let (_, server) = serve(&addr.to_string(), &plc).await;
    assert!(
        seen.until(|s| s.state() == Some("up") && s.at("/cell/count") == Some(&Value::Int(42)))
            .await
    );
    bridge.stop().await.unwrap();
    server.abort();
}

#[tokio::test]
async fn sources_that_are_not_tags_are_refused_before_starting() {
    let refused = |points: serde_json::Value| {
        clasp_industrial::create_bridge(spec("127.0.0.1", json!({ "points": points })))
            .err()
            .map(|e| e.to_string())
            .unwrap_or_default()
    };
    let why = refused(json!([{"name": "x", "source": "1Speed"}]));
    assert!(why.contains("letter"), "{why}");
    let why = refused(json!([{"name": "x", "source": "Flags.3", "type": "int"}]));
    assert!(why.contains("one bit"), "{why}");
    let why = refused(json!([{"name": "x", "source": "Speed", "order": "CDAB"}]));
    assert!(why.contains("no order"), "{why}");
    let why = refused(json!([{"name": "x", "source": "Speed", "type": "bcd16"}]));
    assert!(why.contains("register"), "{why}");
    let refused =
        clasp_industrial::create_bridge(spec("127.0.0.1", json!({"slot": 1, "route": "1,0"})));
    assert!(refused.is_err());
}

#[tokio::test]
async fn a_controller_is_looked_through_for_points() {
    let plc = line();
    let (addr, server) = serve("127.0.0.1:0", &plc).await;
    let spec = spec(&addr.to_string(), json!({}));
    assert!(clasp_industrial::browses("logix"));

    let top = clasp_industrial::browse(&spec, None).await.unwrap();
    let find = |found: &[clasp_industrial::Found], source: &str| {
        found
            .iter()
            .find(|f| f.source == source)
            .cloned()
            .unwrap_or_else(|| panic!("no {source} in {found:?}"))
    };
    let speed = find(&top.found, "Speed");
    assert_eq!(
        (speed.class, speed.data_type.as_deref()),
        ("variable", Some("REAL"))
    );
    assert_eq!(speed.value, Some(Value::Float(1450.5)));
    let recipe = find(&top.found, "Recipe");
    assert_eq!(recipe.class, "variable", "a STRING is a value");
    assert_eq!(recipe.value, Some(Value::String("Line 1".into())));
    let program = find(&top.found, "Program:Main");
    assert_eq!((program.class, program.opens), ("folder", true));
    let pump = find(&top.found, "Pump");
    assert_eq!(
        (pump.class, pump.data_type.as_deref()),
        ("object", Some("Motor"))
    );
    let grid = find(&top.found, "Grid");
    assert_eq!(grid.data_type.as_deref(), Some("DINT[3,4]"));

    let main = clasp_industrial::browse(&spec, Some("Program:Main"))
        .await
        .unwrap();
    let step = find(&main.found, "Program:Main.Step");
    assert_eq!(
        (step.name.as_str(), step.value.clone()),
        ("Main.Step", Some(Value::Int(3)))
    );

    let members = clasp_industrial::browse(&spec, Some("Pump")).await.unwrap();
    let sources: Vec<&str> = members.found.iter().map(|f| f.source.as_str()).collect();
    assert_eq!(
        sources,
        ["Pump.Amps", "Pump.Running", "Pump.Name", "Pump.History"]
    );
    let name = find(&members.found, "Pump.Name");
    assert_eq!(name.value, Some(Value::String("Feed".into())));
    assert_eq!(
        name.kind,
        Some("string"),
        "a STRING20 is text when its point says so"
    );
    assert_eq!(find(&members.found, "Pump.Amps").kind, None);
    assert_eq!(find(&members.found, "Pump.History").class, "object");

    let history = clasp_industrial::browse(&spec, Some("Pump.History"))
        .await
        .unwrap();
    assert_eq!(history.found.len(), 5);
    assert_eq!(history.found[4].source, "Pump.History[4]");
    let cells = clasp_industrial::browse(&spec, Some("Grid")).await.unwrap();
    assert_eq!(cells.found.len(), 12);
    let cell = find(&cells.found, "Grid[1,2]");
    assert_eq!(cell.value, Some(Value::Int(12)));

    let csv = clasp_industrial::points_csv(&members.found);
    assert!(csv.contains("pump.amps,Pump.Amps,,"), "{csv}");
    assert!(csv.contains("pump.name,Pump.Name,string,"), "{csv}");
    let points = clasp_industrial::points_from_csv(&csv).unwrap();
    assert_eq!(points[2].kind.as_deref(), Some("string"));
    assert!(clasp_industrial::browse(&spec, Some("Nothing"))
        .await
        .is_err());
    server.abort();
}
