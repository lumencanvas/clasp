//! The IEC 61850 gateway against the iec61850-kit server serving
//! examples/iec61850_bay.icd: measurements by an unbuffered report, the
//! breaker and the trip by a buffered one, settings read and written, a
//! whole data object as a map, quality, a direct control whose breaker
//! follows, a select-before-operate control with enhanced security, a
//! refused control, and an IED that goes away and comes back with what it
//! buffered meanwhile.

#![cfg(feature = "iec61850")]

use clasp_bridge::{BridgeEvent, BridgeSpec};
use clasp_core::{Message, SetMessage, Value};
use iec61850_kit::client::AddCause;
use iec61850_kit::proto::data::{Dbpos, Value as Mms};
use iec61850_kit::server::{Ied, Server, ServerHandle, Stage};
use iec61850_kit::{Quality, Validity};
use serde_json::json;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::mpsc;

#[path = "iec61850_support/proxy.rs"]
mod proxy;

const BAY: &str = include_str!("../examples/iec61850_bay.icd");

struct Seen {
    events: mpsc::Receiver<BridgeEvent>,
    values: HashMap<String, Value>,
    /// Every value each address was given, in order.
    history: HashMap<String, Vec<Value>>,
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
                            self.history
                                .entry(set.address.clone())
                                .or_default()
                                .push(set.value.clone());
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

    fn status(&self, key: &str) -> Option<Value> {
        match self.at("/bay/_status") {
            Some(Value::Map(m)) => m.get(key).cloned(),
            _ => None,
        }
    }

    fn state(&self) -> Option<String> {
        match self.status("state") {
            Some(Value::String(s)) => Some(s),
            _ => None,
        }
    }
}

/// The bay on `addr`, its breaker following CSWI1, CSWI2 refusing to
/// open, every control noted in `operated`.
fn ied(addr: &str, operated: Arc<Mutex<Vec<String>>>) -> (ServerHandle, String) {
    let mut server = Server::bind(addr, Ied::from_scl(BAY, Some("BAY1")).unwrap()).unwrap();
    let addr = server.local_addr().unwrap().to_string();
    let handle = server.handle();
    // The breaker follows from a thread of its own: the server is not to
    // be changed from inside its control hook.
    let breaker = server.handle();
    let (follow, positions) = std::sync::mpsc::channel::<Mms>();
    std::thread::spawn(move || {
        for position in positions {
            breaker
                .txn()
                .set("BAY1LD0/XCBR1$ST$Pos$stVal", position)
                .commit();
        }
    });
    let follow = Mutex::new(follow);
    server.on_control(Box::new(move |event| {
        if event.stage != Stage::Operate {
            return Ok(());
        }
        operated
            .lock()
            .unwrap()
            .push(format!("{} {:?}", event.object, event.request.ctl_val));
        if event.object.ends_with("CSWI1$CO$Pos") {
            let _ = follow.lock().unwrap().send(event.request.ctl_val.clone());
        }
        if event.object.ends_with("CSWI2$CO$Pos") && event.request.ctl_val == Mms::dbpos(Dbpos::Off)
        {
            return Err(AddCause::BlockedByInterlocking);
        }
        Ok(())
    }));
    handle
        .txn()
        .set("BAY1LD0/MMXU1$MX$TotW$mag$f", Mms::Float32(1200.0))
        .set("BAY1LD0/MMXU1$MX$Hz$mag$f", Mms::Float32(50.0))
        .set("BAY1LD0/XCBR1$ST$Pos$stVal", Mms::dbpos(Dbpos::Off))
        .set("BAY1LD0/LLN0$ST$Mod$stVal", Mms::Integer(1))
        .set("BAY1LD0/PTOC1$SP$StrVal$setMag$f", Mms::Float32(400.0))
        .set("BAY1LD0/PTOC1$SP$OpDlTmms$setVal", Mms::Integer(120))
        .commit();
    std::thread::spawn(move || {
        let _ = server.run();
    });
    (handle, addr)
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
        id: "bay".into(),
        protocol: "iec61850".into(),
        addr,
        options: Some(json!({
            "namespace": "/bay",
            "writes": true,
            "interval_ms": 300,
            "timeout_ms": 2000,
            "originator": "test",
            "reports": ["BAY1LD0/LLN0$RP$urcbMeas", "BAY1LD0/LLN0.brcbStatus[BR]"],
            "points": [
                {"name": "watts", "source": "BAY1LD0/MMXU1.TotW.mag.f[MX]", "unit": "W"},
                {"name": "hz", "source": "BAY1LD0/MMXU1$MX$Hz$mag$f"},
                {"name": "totw", "source": "BAY1LD0/MMXU1.TotW[MX]"},
                {"name": "trip", "source": "BAY1LD0/PTRC1.Tr.general[ST]"},
                {"name": "breaker", "source": "BAY1LD0/XCBR1.Pos.stVal[ST]"},
                {"name": "mode", "source": "BAY1LD0/LLN0.Mod.stVal[ST]"},
                {"name": "pickup", "source": "BAY1LD0/PTOC1.StrVal.setMag.f[SP]", "access": "readwrite"},
                {"name": "delay", "source": "BAY1LD0/PTOC1.OpDlTmms.setVal[SP]", "access": "readwrite"},
                {"name": "close", "source": "BAY1LD0/CSWI1.Pos[CO]", "access": "write"},
                {"name": "isolate", "source": "BAY1LD0/CSWI2.Pos[CO]", "access": "write"},
                {"name": "isolator", "source": "BAY1LD0/CSWI2.Pos.stVal[ST]"},
                {"name": "gone", "source": "BAY1LD0/MMXU1.TotW.mag.i[MX]"}
            ]
        })),
        ..Default::default()
    }
}

#[tokio::test]
async fn a_bay_read_reported_set_and_operated() {
    let operated = Arc::new(Mutex::new(Vec::new()));
    let (handle, addr) = ied("127.0.0.1:0", Arc::clone(&operated));
    let mut bridge = clasp_industrial::create_bridge(spec(addr)).unwrap();
    let mut seen = Seen {
        events: bridge.start().await.unwrap(),
        values: HashMap::new(),
        history: HashMap::new(),
        errors: Vec::new(),
    };
    assert!(
        seen.until(|s| s.state().as_deref() == Some("up")
            && s.at("/bay/watts") == Some(&Value::Float(1200.0))
            && s.at("/bay/hz") == Some(&Value::Float(50.0))
            && s.at("/bay/breaker") == Some(&Value::Int(1))
            && s.at("/bay/trip") == Some(&Value::Bool(false))
            && s.at("/bay/mode") == Some(&Value::Int(1))
            && s.at("/bay/pickup") == Some(&Value::Float(400.0))
            && s.at("/bay/delay") == Some(&Value::Int(120))
            && s.at("/bay/_quality/gone").is_some())
            .await,
        "{:?} {:?}",
        seen.values,
        seen.errors
    );
    // A whole data object, as a map of its parts.
    let Some(Value::Map(totw)) = seen.at("/bay/totw") else {
        panic!("{:?}", seen.at("/bay/totw"));
    };
    assert_eq!(totw.get("q"), Some(&Value::Int(0)));
    // Changes come by report.
    handle
        .txn()
        .set("BAY1LD0/MMXU1$MX$TotW$mag$f", Mms::Float32(1500.5))
        .set("BAY1LD0/PTRC1$ST$Tr$general", Mms::Boolean(true))
        .commit();
    assert!(
        seen.until(|s| s.at("/bay/watts") == Some(&Value::Float(1500.5))
            && s.at("/bay/trip") == Some(&Value::Bool(true)))
            .await,
        "{:?}",
        seen.values
    );
    // A questionable measurement is uncertain; an invalid one is bad.
    let doubt = Quality {
        validity: Validity::Questionable,
        old_data: true,
        ..Quality::default()
    };
    handle
        .txn()
        .set("BAY1LD0/MMXU1$MX$Hz$q", Mms::quality(doubt))
        .commit();
    assert!(
        seen.until(
            |s| s.at("/bay/_quality/hz") == Some(&Value::String("questionable, old data".into()))
        )
        .await,
        "{:?}",
        seen.values
    );
    // Settings written, and read back.
    bridge
        .send(set("/bay/pickup", Value::Float(420.0)))
        .await
        .unwrap();
    bridge
        .send(set("/bay/delay", Value::Int(150)))
        .await
        .unwrap();
    assert!(
        seen.until(|s| s.at("/bay/pickup") == Some(&Value::Float(420.0))
            && s.at("/bay/delay") == Some(&Value::Int(150)))
            .await,
        "{:?} {:?}",
        seen.values,
        seen.errors
    );
    // The breaker closes on a direct control; its position follows by report.
    bridge
        .send(set("/bay/close", Value::Bool(true)))
        .await
        .unwrap();
    assert!(
        seen.until(|s| s.at("/bay/breaker") == Some(&Value::Int(2)))
            .await,
        "{:?} {:?}",
        seen.values,
        seen.errors
    );
    // Select before operate with enhanced security: closes, then is
    // refused opening by its interlock.
    bridge
        .send(set("/bay/isolate", Value::String("on".into())))
        .await
        .unwrap();
    assert!(
        seen.until(|s| s.at("/bay/isolator") == Some(&Value::Int(2)))
            .await,
        "{:?} {:?}",
        seen.values,
        seen.errors
    );
    bridge
        .send(set("/bay/isolate", Value::Bool(false)))
        .await
        .unwrap();
    assert!(
        seen.until(|s| s.status("refused") == Some(Value::Int(1)))
            .await,
        "{:?} {:?}",
        seen.values,
        seen.errors
    );
    let why = match seen.status("last_write") {
        Some(Value::Map(m)) => m.get("why").cloned(),
        _ => None,
    };
    assert!(
        matches!(&why, Some(Value::String(w)) if w.contains("BlockedByInterlocking")),
        "{why:?}"
    );
    assert_eq!(seen.at("/bay/isolator"), Some(&Value::Int(2)));
    let operated = operated.lock().unwrap().clone();
    assert_eq!(operated.len(), 3, "{operated:?}");
    assert!(operated[0].contains("CSWI1"), "{operated:?}");
    assert!(operated[1].contains("CSWI2"), "{operated:?}");
}

#[tokio::test]
async fn an_ied_that_goes_away_comes_back_with_what_it_buffered() {
    let operated = Arc::new(Mutex::new(Vec::new()));
    let (handle, addr) = ied("127.0.0.1:0", operated);
    let proxy = proxy::Proxy::new(addr);
    let mut bridge = clasp_industrial::create_bridge(spec(proxy.addr.clone())).unwrap();
    let mut seen = Seen {
        events: bridge.start().await.unwrap(),
        values: HashMap::new(),
        history: HashMap::new(),
        errors: Vec::new(),
    };
    assert!(
        seen.until(|s| s.state().as_deref() == Some("up")
            && s.at("/bay/trip") == Some(&Value::Bool(false)))
            .await,
        "{:?} {:?}",
        seen.values,
        seen.errors
    );
    proxy.cut();
    assert!(
        seen.until(|s| s.state().as_deref() == Some("down")).await,
        "{:?}",
        seen.values
    );
    // A trip and its reset while the gateway is away: the buffered block
    // keeps both, where an interrogation would say only that it is off.
    handle
        .txn()
        .set("BAY1LD0/PTRC1$ST$Tr$general", Mms::Boolean(true))
        .commit();
    handle
        .txn()
        .set("BAY1LD0/PTRC1$ST$Tr$general", Mms::Boolean(false))
        .commit();
    handle
        .txn()
        .set("BAY1LD0/MMXU1$MX$TotW$mag$f", Mms::Float32(900.0))
        .commit();
    proxy.restore();
    assert!(
        seen.until(|s| s.state().as_deref() == Some("up")
            && s.at("/bay/watts") == Some(&Value::Float(900.0))
            && s.history.get("/bay/trip").is_some_and(|h| h.len() >= 3))
            .await,
        "{:?} {:?} {:?}",
        seen.values,
        seen.history.get("/bay/trip"),
        seen.errors
    );
    assert_eq!(
        seen.history["/bay/trip"][..3],
        [Value::Bool(false), Value::Bool(true), Value::Bool(false)]
    );
}
