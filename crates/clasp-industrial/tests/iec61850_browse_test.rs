//! Looking through the bay of examples/iec61850_bay.icd: its logical
//! device, its nodes, a node's objects and report control blocks, and an
//! object's attributes with their values.

#![cfg(feature = "iec61850")]

use clasp_bridge::BridgeSpec;
use clasp_core::Value;
use clasp_industrial::browse::{browse, Found};
use iec61850_kit::proto::data::Value as Mms;
use iec61850_kit::server::{Ied, Server};
use serde_json::json;

const BAY: &str = include_str!("../examples/iec61850_bay.icd");

fn find<'a>(found: &'a [Found], source: &str) -> &'a Found {
    found
        .iter()
        .find(|f| f.source == source)
        .unwrap_or_else(|| {
            panic!(
                "no {source} in {:?}",
                found.iter().map(|f| &f.source).collect::<Vec<_>>()
            )
        })
}

#[tokio::test]
async fn a_bay_looked_through_to_its_values() {
    let server = Server::bind("127.0.0.1:0", Ied::from_scl(BAY, Some("BAY1")).unwrap()).unwrap();
    let addr = server.local_addr().unwrap().to_string();
    server
        .handle()
        .txn()
        .set("BAY1LD0/MMXU1$MX$TotW$mag$f", Mms::Float32(1200.0))
        .commit();
    std::thread::spawn(move || {
        let _ = server.run();
    });
    let spec = BridgeSpec {
        id: "bay".into(),
        protocol: "iec61850".into(),
        addr,
        options: Some(json!({"points": []})),
        ..Default::default()
    };
    let top = browse(&spec, None).await.unwrap();
    assert_eq!(find(&top.found, "BAY1LD0").class, "folder");

    let ld = browse(&spec, Some("BAY1LD0")).await.unwrap();
    for ln in ["BAY1LD0/LLN0", "BAY1LD0/MMXU1", "BAY1LD0/CSWI1"] {
        assert!(find(&ld.found, ln).opens);
    }

    let lln0 = browse(&spec, Some("BAY1LD0/LLN0")).await.unwrap();
    let brcb = find(&lln0.found, "BAY1LD0/LLN0.brcbStatus[BR]");
    assert!(brcb
        .description
        .as_deref()
        .unwrap()
        .contains("BAY1LD0/LLN0$BR$brcbStatus"));
    assert!(find(&lln0.found, "BAY1LD0/LLN0.Mod[ST]").opens);

    let cswi = browse(&spec, Some("BAY1LD0/CSWI1")).await.unwrap();
    let control = find(&cswi.found, "BAY1LD0/CSWI1.Pos[CO]");
    assert_eq!(control.class, "variable");
    assert!(control.writable);

    let totw = browse(&spec, Some("BAY1LD0/MMXU1.TotW[MX]")).await.unwrap();
    assert!(find(&totw.found, "BAY1LD0/MMXU1.TotW.mag[MX]").opens);
    let q = find(&totw.found, "BAY1LD0/MMXU1.TotW.q[MX]");
    assert_eq!((q.class, q.readable, q.writable), ("variable", true, false));
    assert_eq!(q.value, Some(Value::Int(0)));

    let mag = browse(&spec, Some("BAY1LD0/MMXU1.TotW.mag[MX]"))
        .await
        .unwrap();
    let f = find(&mag.found, "BAY1LD0/MMXU1.TotW.mag.f[MX]");
    assert_eq!(f.value, Some(Value::Float(1200.0)));
    assert_eq!(f.data_type.as_deref(), Some("FLOAT32"));

    let pickup = browse(&spec, Some("BAY1LD0/PTOC1.StrVal.setMag[SP]"))
        .await
        .unwrap();
    assert!(find(&pickup.found, "BAY1LD0/PTOC1.StrVal.setMag.f[SP]").writable);
}
