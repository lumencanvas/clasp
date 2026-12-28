//! The IEC 61850 gateway reading an IED's log: the iec61850-kit server
//! serving examples/iec61850_bay.icd logs the breaker and the trip
//! (lcbEvents). Entries logged after the gateway starts come as events,
//! those logged while it was away come when it is back, the whole log
//! comes with log_from oldest, and a block the IED lacks is said once.

#![cfg(feature = "iec61850")]

use clasp_bridge::BridgeSpec;
use clasp_core::Value;
use iec61850_kit::proto::data::{Dbpos, Value as Mms};
use iec61850_kit::server::{Ied, Server, ServerHandle};
use serde_json::json;

#[path = "iec61850_support/proxy.rs"]
mod proxy;
#[path = "iec61850_support/seen.rs"]
mod seen;
use seen::Seen;

const BAY: &str = include_str!("../examples/iec61850_bay.icd");
const LOG: &str = "/bay/_log/lcbevents";

fn ied() -> (ServerHandle, String) {
    let server = Server::bind("127.0.0.1:0", Ied::from_scl(BAY, Some("BAY1")).unwrap()).unwrap();
    let addr = server.local_addr().unwrap().to_string();
    let handle = server.handle();
    handle
        .txn()
        .set("BAY1LD0/XCBR1$ST$Pos$stVal", Mms::dbpos(Dbpos::Off))
        .commit();
    std::thread::spawn(move || {
        let _ = server.run();
    });
    (handle, addr)
}

fn trip(handle: &ServerHandle, on: bool) {
    handle
        .txn()
        .set("BAY1LD0/PTRC1$ST$Tr$general", Mms::Boolean(on))
        .commit();
}

fn spec(addr: String, logs: serde_json::Value, from: &str) -> BridgeSpec {
    BridgeSpec {
        id: "bay".into(),
        protocol: "iec61850".into(),
        addr,
        options: Some(json!({
            "namespace": "/bay",
            "interval_ms": 200,
            "timeout_ms": 2000,
            "logs": logs,
            "log_from": from,
            "points": [{"name": "breaker", "source": "BAY1LD0/XCBR1.Pos.stVal[ST]"}]
        })),
        ..Default::default()
    }
}

/// The events at the log's address, and what each says the trip was.
fn trips(seen: &Seen) -> Vec<Option<bool>> {
    seen.history
        .get(LOG)
        .map(|events| events.iter().map(tripped).collect())
        .unwrap_or_default()
}

fn tripped(event: &Value) -> Option<bool> {
    let Value::Map(m) = event else { return None };
    let Some(Value::Map(values)) = m.get("values") else {
        return None;
    };
    values
        .iter()
        .find(|(k, _)| k.contains("PTRC1"))
        .and_then(|(_, v)| match v {
            Value::Bool(b) => Some(*b),
            // A whole data object, as its parts in order: general, q, t.
            Value::Array(parts) => match parts.first() {
                Some(Value::Bool(b)) => Some(*b),
                _ => None,
            },
            _ => None,
        })
}

#[tokio::test]
async fn entries_come_as_events_and_resume_after_a_cut() {
    let (handle, addr) = ied();
    // Logged before the gateway starts: not sent unless asked for.
    trip(&handle, true);
    trip(&handle, false);
    let proxy = proxy::Proxy::new(addr.clone());
    let mut bridge = clasp_industrial::create_bridge(spec(
        proxy.addr.clone(),
        json!(["BAY1LD0/LLN0.lcbEvents[LG]"]),
        "now",
    ))
    .unwrap();
    let mut seen = Seen::new(bridge.start().await.unwrap());
    assert!(seen.until(|s| s.state().as_deref() == Some("up")).await);
    trip(&handle, true);
    assert!(
        seen.until(|s| trips(s).contains(&Some(true))).await,
        "{:?}",
        seen.history.get(LOG)
    );
    assert_eq!(
        trips(&seen),
        [Some(true)],
        "only what was logged after starting"
    );
    let Some(Value::Map(entry)) = seen.history[LOG].first() else {
        panic!("a map")
    };
    assert!(matches!(&entry["time"], Value::String(t) if t.ends_with('Z')));
    assert_eq!(
        entry["reason"],
        Value::Array(vec![Value::String("data-change".into())])
    );

    // Away while the trip resets and trips again: both come once back.
    proxy.cut();
    assert!(seen.until(|s| s.state().as_deref() != Some("up")).await);
    trip(&handle, false);
    trip(&handle, true);
    proxy.restore();
    assert!(
        seen.until(|s| trips(s).len() >= 3).await,
        "{:?}",
        seen.history.get(LOG)
    );
    assert_eq!(trips(&seen), [Some(true), Some(false), Some(true)]);
    assert!(
        seen.until(|s| s.status("log_entries") == Some(Value::Int(3)))
            .await
    );
    bridge.stop().await.unwrap();

    // From the oldest: everything logged, the earliest two too.
    let mut bridge = clasp_industrial::create_bridge(spec(
        addr,
        json!(["BAY1LD0/LLN0$LG$lcbEvents", "BAY1LD0/LLN0$LG$nope"]),
        "oldest",
    ))
    .unwrap();
    let mut seen = Seen::new(bridge.start().await.unwrap());
    assert!(
        seen.until(|s| trips(s).iter().flatten().count() >= 5).await,
        "{:?}",
        seen.history.get(LOG)
    );
    // The breaker's first position was logged too, with no trip in it.
    let tripping: Vec<_> = trips(&seen).into_iter().flatten().map(Some).collect();
    assert_eq!(
        tripping[..5],
        [Some(true), Some(false), Some(true), Some(false), Some(true)]
    );
    // A block the IED lacks is said once, at its own address.
    let nope = "/bay/_log/nope";
    assert!(seen.until(|s| s.history.contains_key(nope)).await);
    assert!(
        seen.until(|s| s.status("polls").is_some_and(|p| p != Value::Int(0)))
            .await
    );
    let said = &seen.history[nope];
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(matches!(&said[0], Value::Map(m) if m.contains_key("error")));
    bridge.stop().await.unwrap();
}
