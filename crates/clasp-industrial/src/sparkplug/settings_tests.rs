use super::*;
use serde_json::json;
use std::time::Duration;

#[test]
fn a_broker_and_nothing_else_is_enough() {
    let s = Settings::from_options("plant", "10.0.0.9", &json!(null)).unwrap();
    assert_eq!(
        (
            s.connection.broker.host.as_str(),
            s.connection.broker.port,
            s.connection.broker.tls
        ),
        ("10.0.0.9", 1883, false)
    );
    assert_eq!(s.host_id, "clasp-plant");
    assert_eq!(s.connection.client_id, "clasp-plant");
    assert_eq!(s.namespace, "/sparkplug");
    assert!(s.groups.is_empty());
    assert!(!s.writes && s.rebirth);
    assert_eq!(s.connection.keep_alive, Duration::from_secs(30));
    assert_eq!(s.target(), "sparkplug mqtt://10.0.0.9:1883");
    assert_eq!(s.broker_url(), "mqtt://10.0.0.9:1883");
}

#[test]
fn options_are_read_and_bad_ones_refused() {
    let s = Settings::from_options(
        "p",
        "mqtts://broker.local",
        &json!({"group": ["Plant1", "Plant2"], "host_id": "scada-b", "writes": true,
                "rebirth": false, "username": "u", "password": "p", "keep_alive": 60,
                "namespace": "/plant"}),
    )
    .unwrap();
    assert_eq!(s.groups, vec!["Plant1", "Plant2"]);
    assert_eq!(s.connection.broker.port, 8883);
    assert!(s.writes && !s.rebirth);
    assert_eq!(s.namespace, "/plant");
    let refused = |options| Settings::from_options("p", "broker", &options).unwrap_err();
    assert!(refused(json!({"points": []})).contains("is not an option"));
    assert!(refused(json!({"group": "a/b"})).contains("must not"));
    assert!(refused(json!({"keep_alive": 1})).contains("5 to 3600"));
    assert!(refused(json!({"writes": "yes"})).contains("true or false"));
    assert!(refused(json!({"tls_ca": "/x.pem"})).contains("needs a TLS broker"));
}

#[test]
fn an_edge_node_needs_only_a_broker() {
    let s = EdgeSettings::from_options("scada out", "10.0.0.9", &json!(null)).unwrap();
    assert_eq!((s.group.as_str(), s.node.as_str()), ("CLASP", "scada_out"));
    assert_eq!(s.namespace, "/edge");
    assert_eq!(s.connection.client_id, "clasp-scada_out");
    assert!(!s.writes && s.primary_host.is_none());
    assert_eq!(
        s.target(),
        "sparkplug edge CLASP/scada_out on mqtt://10.0.0.9:1883"
    );
}

#[test]
fn an_edge_node_reads_its_options_and_refuses_bad_ones() {
    let s = EdgeSettings::from_options(
        "e",
        "broker:1884",
        &json!({"group": "Plant1", "node": "Lights", "primary_host": "scada",
                "writes": true, "namespace": "/lights"}),
    )
    .unwrap();
    assert_eq!((s.group.as_str(), s.node.as_str()), ("Plant1", "Lights"));
    assert_eq!(s.primary_host.as_deref(), Some("scada"));
    assert!(s.writes);
    assert_eq!(s.namespace, "/lights");
    assert_eq!(s.connection.broker.port, 1884);
    let refused = |options| EdgeSettings::from_options("e", "broker", &options).unwrap_err();
    assert!(refused(json!({"host_id": "x"})).contains("is not an option"));
    assert!(refused(json!({"node": "a+b"})).contains("must not"));
    assert!(refused(json!({"group": ["a", "b"]})).contains("must be text"));
}
