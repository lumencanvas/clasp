use super::*;
use crate::pubsub::receive::{is_json, topic_publisher};
use serde_json::json;

fn settings(addr: &str, options: serde_json::Value) -> std::result::Result<Settings, String> {
    Settings::from_options("plant", addr, &options)
}

#[test]
fn udp_addresses() {
    let s = settings("opc.udp://239.0.0.1:4840", json!({})).unwrap();
    let Transport::Udp { at, interface } = s.transport else {
        panic!()
    };
    assert_eq!(at.to_string(), "239.0.0.1:4840");
    assert_eq!(interface, None);
    assert_eq!(s.namespace, "/pubsub");
    assert!(s.discovery);
    assert_eq!(s.target(), "opcua-pubsub opc.udp://239.0.0.1:4840");
    for (given, at) in [
        ("239.0.0.1", "239.0.0.1:4840"),
        ("0.0.0.0:4841", "0.0.0.0:4841"),
        ("udp://127.0.0.1:5000", "127.0.0.1:5000"),
    ] {
        let s = settings(given, json!({"interface": "192.168.1.10"})).unwrap();
        let Transport::Udp { at: got, interface } = s.transport else {
            panic!()
        };
        assert_eq!(got.to_string(), at);
        assert_eq!(interface, Some("192.168.1.10".parse().unwrap()));
    }
    for bad in [
        "",
        "http://x",
        "opc.udp://239.0.0.1:0",
        "opc.udp://239.0.0.1:99999",
    ] {
        assert!(settings(bad, json!({})).is_err(), "{bad}");
    }
    assert!(settings("239.0.0.1", json!({"topics": "a/#"})).is_err());
    assert!(settings("239.0.0.1", json!({"interface": "eth0"})).is_err());
}

#[test]
fn brokers_and_topics() {
    let s = settings("mqtt://broker:1883", json!({})).unwrap();
    let Transport::Mqtt { connection, topics } = &s.transport else {
        panic!()
    };
    assert_eq!(topics, &["opcua/#"]);
    assert_eq!(connection.client_id, "clasp-plant");
    let s = settings(
        "mqtt://broker",
        json!({"topics": ["opcua/json/data/+/#", "plant/line1"], "username": "u"}),
    )
    .unwrap();
    let Transport::Mqtt { topics, .. } = &s.transport else {
        panic!()
    };
    assert_eq!(topics.len(), 2);
    for bad in ["a/#/b", "a+/b", ""] {
        assert!(
            settings("mqtt://broker", json!({"topics": [bad]})).is_err(),
            "{bad}"
        );
    }
    assert!(settings("mqtt://broker", json!({"discovery": false})).is_err());
}

#[test]
fn options_refused() {
    assert!(settings("239.0.0.1", json!({"writes": true})).is_err());
    assert!(settings("239.0.0.1", json!({"points": []})).is_err());
    assert!(settings("239.0.0.1", json!({"stale_ms": 50})).is_err());
    let s = settings(
        "239.0.0.1",
        json!({"stale_ms": 0, "publishers": [2234, "urn:a"]}),
    )
    .unwrap();
    assert_eq!(s.stale_after, Some(Duration::ZERO));
    assert!(s.takes("2234") && s.takes("urn:a") && !s.takes("7"));
}

#[test]
fn given_metadata() {
    let s = settings(
        "239.0.0.1",
        json!({"datasets": [{"publisher": 2234, "writer": 62541, "name": "Boiler", "fields": [
            "Counter",
            {"name": "Temp", "type": "double", "unit": "°C"},
            {"name": "Name", "type": "String", "max_length": 16},
            {"name": "Grid", "type": "Int16", "dimensions": [2, 3]}
        ]}]}),
    )
    .unwrap();
    let known = &s.datasets[&("2234".to_string(), 62541)];
    assert_eq!(known.metadata.name, "Boiler");
    assert_eq!(known.metadata.fields[0].builtin, 0);
    assert_eq!(known.metadata.fields[1].builtin, 11);
    assert_eq!(known.units[1].as_deref(), Some("°C"));
    assert_eq!(known.metadata.fields[2].max_string_length, 16);
    assert_eq!(known.metadata.fields[3].value_rank, 2);
    for bad in [
        json!([{"writer": 1, "fields": ["a"]}]),
        json!([{"publisher": "p", "writer": 70000, "fields": ["a"]}]),
        json!([{"publisher": "p", "writer": 1, "fields": []}]),
        json!([{"publisher": "p", "writer": 1, "fields": [{"name": "a", "type": "Decimal"}]}]),
        json!([{"publisher": "p", "writer": 1, "fields": ["a"]}, {"publisher": "p", "writer": 1, "fields": ["b"]}]),
    ] {
        assert!(settings("239.0.0.1", json!({"datasets": bad})).is_err());
    }
}

#[test]
fn payloads_and_topics() {
    assert!(is_json(b"  {\"Messages\":[]}"));
    assert!(is_json(b"[{}]"));
    assert!(!is_json(&[0xf1, 0x01]));
    assert_eq!(
        topic_publisher("opcua/json/data/press-7/group/writer").as_deref(),
        Some("press-7")
    );
    assert_eq!(
        topic_publisher("plant/opcua/uadp/metadata/2234").as_deref(),
        Some("2234")
    );
    assert_eq!(topic_publisher("devices/x/messages/events"), None);
}
