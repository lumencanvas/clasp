//! Looking through an OPC UA server for points: folders, objects and
//! variables, each variable with its type, access, value, unit and range,
//! named by namespace URI; and what is said when there is nothing there.

#![cfg(feature = "opcua")]

mod support;

use clasp_bridge::BridgeSpec;
use clasp_core::Value;
use clasp_industrial::{browse, browses, Found};
use serde_json::json;
use support::{free_port, listening, Plant, NS};

fn spec(port: u16) -> BridgeSpec {
    BridgeSpec {
        id: "line1".into(),
        protocol: "opcua".into(),
        addr: format!("127.0.0.1:{port}"),
        options: Some(json!({ "points": [], "timeout_ms": 1000 })),
        ..Default::default()
    }
}

fn named<'a>(found: &'a [Found], name: &str) -> &'a Found {
    found
        .iter()
        .find(|f| f.name == name)
        .unwrap_or_else(|| panic!("{name} not found in {found:?}"))
}

#[tokio::test]
async fn a_server_is_looked_through_for_points() {
    assert!(browses("opcua"));
    assert!(!browses("modbus"));
    let pki = tempfile::tempdir().unwrap();
    let port = free_port();
    let plant = Plant::start(port, pki.path(), false);
    listening(port).await;
    let spec = spec(port);

    let top = browse(&spec, None).await.unwrap();
    assert_eq!(top.at, "i=85");
    let line = named(&top.found, "Line1");
    assert_eq!(line.source, format!("nsu={NS};s=Line1"));
    assert_eq!(line.class, "folder");
    assert!(line.opens);
    assert_eq!(named(&top.found, "Server").class, "object");

    let inside = browse(&spec, Some(&line.source)).await.unwrap();
    assert_eq!(inside.at, line.source);
    assert!(!inside.more);
    let temp = named(&inside.found, "Temp");
    assert_eq!(temp.source, format!("nsu={NS};s=Temp"));
    assert_eq!(temp.class, "variable");
    assert_eq!(temp.data_type.as_deref(), Some("Float"));
    assert!(temp.readable && !temp.writable);
    assert_eq!(temp.value, Some(Value::Float(21.5)));
    assert_eq!(temp.unit.as_deref(), Some("\u{b0}C"));
    assert_eq!(temp.range, Some([0.0, 100.0]));
    // Its unit and range are properties, not more to look through.
    assert!(!temp.opens);
    let sp = named(&inside.found, "SP");
    assert_eq!(sp.data_type.as_deref(), Some("UInt16"));
    assert!(sp.writable);
    assert_eq!(sp.value, Some(Value::Int(500)));
    assert_eq!(
        named(&inside.found, "Name").value,
        Some(Value::String("press-1".into()))
    );
    let motor = named(&inside.found, "Motor");
    assert_eq!(motor.class, "object");

    // A source by index works as well as one by URI.
    let by_index = format!("ns={};s=Motor", plant.ns);
    let speed = browse(&spec, Some(&by_index)).await.unwrap();
    assert_eq!(speed.at, format!("nsu={NS};s=Motor"));
    assert_eq!(
        named(&speed.found, "Speed").value,
        Some(Value::Float(1450.0))
    );

    let missing = browse(&spec, Some("nsu=urn:nowhere;s=X"))
        .await
        .unwrap_err();
    assert!(missing.contains("no namespace urn:nowhere"), "{missing}");
    let unknown = browse(&spec, Some(&format!("ns={};s=Nope", plant.ns)))
        .await
        .unwrap_err();
    assert!(unknown.contains("BadNodeIdUnknown"), "{unknown}");
    let typo = browse(&spec, Some("Line1")).await.unwrap_err();
    assert!(typo.contains("not a node id"), "{typo}");

    // Nothing written to disk without security.
    assert!(!std::path::Path::new("pki/opcua").exists());
    plant.stop().await;

    let gone = browse(&spec, None).await.unwrap_err();
    assert!(gone.contains(&format!("127.0.0.1:{port}")), "{gone}");
}
