//! A bay whose points all come from its SCL file: the data sets' members
//! by report, the controls and their states, with no point listed.

#![cfg(feature = "iec61850")]

use clasp_bridge::BridgeSpec;
use clasp_core::{Message, SetMessage, Value};
use iec61850_kit::proto::data::{Dbpos, Value as Mms};
use iec61850_kit::server::{Ied, Server};
use serde_json::json;

#[path = "iec61850_support/seen.rs"]
mod seen;
use seen::Seen;

const BAY: &str = include_str!("../examples/iec61850_bay.icd");

#[tokio::test]
async fn a_bay_from_its_scl_file_reads_reports_and_operates() {
    let server = Server::bind("127.0.0.1:0", Ied::from_scl(BAY, Some("BAY1")).unwrap()).unwrap();
    let addr = server.local_addr().unwrap().to_string();
    let handle = server.handle();
    handle
        .txn()
        .set("BAY1LD0/MMXU1$MX$Hz$mag$f", Mms::Float32(50.0))
        .set("BAY1LD0/XCBR1$ST$Pos$stVal", Mms::dbpos(Dbpos::Off))
        .commit();
    std::thread::spawn(move || {
        let _ = server.run();
    });
    let spec = BridgeSpec {
        id: "bay".into(),
        protocol: "iec61850".into(),
        addr,
        options: Some(json!({
            "namespace": "/bay",
            "writes": true,
            "interval_ms": 300,
            "scl": BAY,
            "reports": ["BAY1LD0/LLN0$RP$urcbMeas", "BAY1LD0/LLN0$BR$brcbStatus"],
        })),
        ..Default::default()
    };
    let mut bridge = clasp_industrial::create_bridge(spec).unwrap();
    let mut seen = Seen::new(bridge.start().await.unwrap());
    let hz = |s: &Seen| match s.at("/bay/mmxu1/hz") {
        Some(Value::Map(m)) => m.get("mag").cloned(),
        _ => None,
    };
    assert!(
        seen.until(|s| s.state().as_deref() == Some("up")
            && hz(s).is_some()
            && s.at("/bay/xcbr1/pos/stval") == Some(&Value::Int(1))
            && s.at("/bay/ptrc1/tr").is_some()
            && s.at("/bay/cswi1/pos/stval").is_some())
            .await,
        "{:?} {:?}",
        seen.values,
        seen.errors
    );
    // The quality rode with the breaker's position: it is no point of its own.
    assert!(seen.at("/bay/xcbr1/pos/q").is_none());

    // A report carries a change.
    handle
        .txn()
        .set("BAY1LD0/MMXU1$MX$Hz$mag$f", Mms::Float32(49.9))
        .commit();
    let f = |s: &Seen| match hz(s) {
        Some(Value::Map(m)) => m.get("f").cloned(),
        _ => None,
    };
    assert!(
        seen.until(|s| f(s) == Some(Value::Float(49.9))).await,
        "{:?}",
        hz(&seen)
    );

    // The control from the file operates it, and its state follows.
    bridge
        .send(Message::Set(SetMessage {
            address: "/bay/cswi1/pos/operate".into(),
            value: Value::Bool(true),
            revision: None,
            lock: false,
            unlock: false,
            ttl: None,
        }))
        .await
        .unwrap();
    assert!(
        seen.until(|s| s.at("/bay/cswi1/pos/stval") == Some(&Value::Int(2)))
            .await,
        "{:?} {:?}",
        seen.values,
        seen.errors
    );
    bridge.stop().await.unwrap();
}
