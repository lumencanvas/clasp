//! The M-Bus gateway against a simulated bus behind a TCP gateway: meters
//! read by primary and by secondary address, a meter that sends two
//! telegrams, one in trouble and one that is not there, a converter that
//! echoes, a search of the bus, a meter's records browsed, and a gateway
//! that goes away and comes back.

#![cfg(feature = "mbus")]

mod mbus_support;

use clasp_bridge::{BridgeEvent, BridgeSpec};
use clasp_core::{Message, Value};
use mbus_support::{serve, Line};
use serde_json::json;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::mpsc;

struct Seen {
    events: mpsc::Receiver<BridgeEvent>,
    values: HashMap<String, Value>,
}

impl Seen {
    async fn until(&mut self, check: impl Fn(&Seen) -> bool) -> bool {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
        while !check(self) {
            let Ok(Some(event)) = tokio::time::timeout_at(deadline, self.events.recv()).await
            else {
                return false;
            };
            if let BridgeEvent::ToClasp(message) = event {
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
        }
        true
    }

    fn at(&self, address: &str) -> Option<&Value> {
        self.values.get(address)
    }

    fn number(&self, address: &str) -> Option<f64> {
        self.at(address).and_then(Value::as_f64)
    }

    fn state(&self) -> Option<&str> {
        match self.values.get("/heat/_status") {
            Some(Value::Map(map)) => match map.get("state") {
                Some(Value::String(s)) => Some(s),
                _ => None,
            },
            _ => None,
        }
    }
}

async fn bus(echo: bool) -> (String, Arc<Mutex<Line>>, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let mut line = Line::standard();
    line.echo = echo;
    let line = Arc::new(Mutex::new(line));
    let task = serve(listener, Arc::clone(&line));
    (addr, line, task)
}

fn points() -> serde_json::Value {
    json!([
        {"name": "energy", "source": "1 energy"},
        {"name": "energy_mwh", "source": "1 energy", "unit": "MWh"},
        {"name": "supply", "source": "1 flow temperature"},
        {"name": "status", "source": "1 status"},
        {"name": "water", "source": "87654321 volume"},
        {"name": "water_last", "source": "87654321 volume storage 1"},
        {"name": "gas", "source": "3 volume"},
        {"name": "gj", "source": "55667788 energy"},
        {"name": "missing", "source": "9 energy"},
    ])
}

fn spec(addr: &str, options: serde_json::Value) -> BridgeSpec {
    BridgeSpec {
        id: "heat".into(),
        protocol: "mbus".into(),
        addr: format!("tcp://{addr}"),
        options: Some(options),
        ..Default::default()
    }
}

#[tokio::test]
async fn meters_by_primary_and_secondary_address() {
    let (addr, line, server) = bus(false).await;
    let mut bridge = clasp_industrial::create_bridge(spec(
        &addr,
        json!({
            "namespace": "/heat",
            "interval_ms": 500,
            "slack_ms": 20,
            "retries": 1,
            "points": points(),
        }),
    ))
    .unwrap();
    let mut seen = Seen {
        events: bridge.start().await.unwrap(),
        values: HashMap::new(),
    };
    assert!(
        seen.until(|s| s.at("/heat/gj").is_some()
            && s.at("/heat/_quality/missing").is_some()
            && s.at("/heat/water_last").is_some())
            .await,
        "{:?}",
        seen.values
    );
    assert_eq!(seen.state(), Some("up"));
    let energy = seen.number("/heat/energy").unwrap();
    assert!((12_346.0..12_400.0).contains(&energy), "{energy}");
    assert!((seen.number("/heat/energy_mwh").unwrap() - energy / 1000.0).abs() < 1e-9);
    assert_eq!(seen.at("/heat/supply"), Some(&Value::Float(70.15)));
    let Some(Value::Map(status)) = seen.at("/heat/status") else {
        panic!("{:?}", seen.at("/heat/status"))
    };
    assert_eq!(status["application"], Value::String("ok".into()));
    // The water meter's second telegram, by its identification number.
    assert!(seen.number("/heat/water").unwrap() >= 123.457);
    assert_eq!(seen.at("/heat/water_last"), Some(&Value::Float(120.0)));
    // A meter in trouble: its value, in doubt.
    assert_eq!(seen.at("/heat/gas"), Some(&Value::Float(99.0)));
    assert_eq!(
        seen.at("/heat/_quality/gas"),
        Some(&Value::String("the meter reports a temporary error".into()))
    );
    // A heat meter counting in GJ, with no primary address.
    assert!((seen.number("/heat/gj").unwrap() - 1000.0).abs() < 1e-9);
    assert_eq!(
        seen.at("/heat/_quality/missing"),
        Some(&Value::String(
            "meter 9 does not answer: heard nothing".into()
        ))
    );
    // Its energy counts up with each readout, and the next poll says so.
    assert!(
        seen.until(|s| s.number("/heat/energy").is_some_and(|e| e > energy))
            .await
    );
    // The secondary meters were selected, read and let go.
    let heard = line.lock().unwrap().heard.clone();
    assert!(
        heard
            .iter()
            .any(|f| f.starts_with("680B0B6873FD52") && f.contains("21436587")),
        "{heard:?}"
    );
    assert!(heard.iter().any(|f| f == "1040FD3D16"), "{heard:?}");

    // The gateway goes away: the bus is down, then up again when it is back.
    server.abort();
    let _ = server.await;
    assert!(
        seen.until(|s| s.state() == Some("down")).await,
        "{:?}",
        seen.state()
    );
    let listener = TcpListener::bind(&addr).await.unwrap();
    let back = serve(listener, Arc::clone(&line));
    assert!(seen.until(|s| s.state() == Some("up")).await);
    bridge.stop().await.unwrap();
    back.abort();
}

#[tokio::test]
async fn a_converter_that_echoes() {
    let (addr, _line, server) = bus(true).await;
    let mut bridge = clasp_industrial::create_bridge(spec(
        &addr,
        json!({
            "namespace": "/heat",
            "slack_ms": 20,
            "points": [{"name": "energy", "source": "1 energy"}, {"name": "water", "source": "2 volume storage 1"}],
        }),
    ))
    .unwrap();
    let mut seen = Seen {
        events: bridge.start().await.unwrap(),
        values: HashMap::new(),
    };
    assert!(
        seen.until(|s| s.at("/heat/energy").is_some() && s.at("/heat/water").is_some())
            .await,
        "{:?}",
        seen.values
    );
    assert_eq!(seen.at("/heat/water"), Some(&Value::Float(120.0)));
    assert_eq!(seen.at("/heat/_quality/energy"), None);
    bridge.stop().await.unwrap();
    server.abort();
}

#[tokio::test]
async fn a_bus_searched_and_a_meter_browsed() {
    let (addr, _line, server) = bus(false).await;
    let spec = spec(
        &addr,
        json!({"slack_ms": 10, "points": [{"name": "e", "source": "1 energy"}]}),
    );
    let top = clasp_industrial::browse(&spec, None).await.unwrap();
    let sources: Vec<&str> = top.found.iter().map(|f| f.source.as_str()).collect();
    assert_eq!(sources, ["search", "1", "254"]);

    // The search goes in steps, each ending in a Search on while there
    // is more of the bus to search.
    let mut at = "search".to_string();
    let mut found = Vec::new();
    for _ in 0..10 {
        let step = clasp_industrial::browse(&spec, Some(&at)).await.unwrap();
        assert_eq!(step.at, at);
        let on = step
            .found
            .iter()
            .find(|f| f.label.as_deref() == Some("Search on"));
        let next = on.map(|f| f.source.clone());
        found.extend(
            step.found
                .into_iter()
                .filter(|f| f.opens && f.class == "object"),
        );
        match next {
            Some(next) => at = next,
            None => break,
        }
    }
    let mut meters: Vec<&str> = found.iter().map(|f| f.source.as_str()).collect();
    meters.sort();
    assert_eq!(meters, ["11223344", "12345678", "55667788", "87654321"]);
    let heat = found.iter().find(|f| f.source == "12345678").unwrap();
    assert_eq!(heat.label.as_deref(), Some("12345678 KAM heat (outlet) v1"));
    // Going on from 5 finds what starts 5 and up, then says the bus is done.
    let from_5 = clasp_industrial::browse(&spec, Some("search 5"))
        .await
        .unwrap();
    let sources: Vec<&str> = from_5.found.iter().map(|f| f.source.as_str()).collect();
    assert_eq!(sources, ["55667788", "87654321"]);
    let from_9 = clasp_industrial::browse(&spec, Some("search 9"))
        .await
        .unwrap();
    assert_eq!(from_9.found.len(), 1);
    assert_eq!(from_9.found[0].label.as_deref(), Some("No more meters"));
    assert!(!from_9.found[0].opens);
    let odd = clasp_industrial::browse(&spec, Some("search 4x"))
        .await
        .unwrap_err();
    assert!(odd.contains("up to 8 digits"), "{odd}");

    let records = clasp_industrial::browse(&spec, Some("12345678"))
        .await
        .unwrap();
    let by_source: HashMap<&str, &clasp_industrial::Found> = records
        .found
        .iter()
        .map(|f| (f.source.as_str(), f))
        .collect();
    let energy = by_source["12345678 energy"];
    assert_eq!(energy.unit.as_deref(), Some("kWh"));
    assert!(energy.value.as_ref().and_then(Value::as_f64).is_some());
    assert_eq!(
        by_source["12345678 flow temperature"].value,
        Some(Value::Float(70.15))
    );
    assert_eq!(
        by_source["12345678 energy storage 1"].value,
        Some(Value::Float(12_000.0))
    );
    assert!(by_source.contains_key("12345678 status"));
    assert!(by_source.contains_key("12345678 meter"));
    // What it browsed makes points that read.
    let csv = clasp_industrial::points_csv(&records.found);
    assert!(
        csv.contains("12345678_energy,12345678 energy,,kWh"),
        "{csv}"
    );
    let gas = clasp_industrial::browse(&spec, Some("3")).await.unwrap();
    let flagged = gas
        .found
        .iter()
        .find(|f| f.source == "3 flow temperature")
        .unwrap();
    assert_eq!(flagged.value, None);
    assert_eq!(
        flagged.description.as_deref(),
        Some("the meter flags the record: data error")
    );
    let none = clasp_industrial::browse(&spec, Some("9"))
        .await
        .unwrap_err();
    assert!(none.contains("no reply"), "{none}");
    // Every meter answers 254 at once on a bus with more than one.
    let all = clasp_industrial::browse(&spec, Some("254"))
        .await
        .unwrap_err();
    assert!(all.contains("garbled"), "{all}");
    // A master already on the bus: the gateway lets no second one in.
    let held = tokio::net::TcpStream::connect(&addr).await.unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;
    let busy = clasp_industrial::browse(&spec, Some("1"))
        .await
        .unwrap_err();
    assert!(
        busy.contains("closed the connection") && busy.contains("one master"),
        "{busy}"
    );
    drop(held);
    server.abort();
}
