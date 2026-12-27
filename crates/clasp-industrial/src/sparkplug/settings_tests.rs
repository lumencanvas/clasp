use super::*;
use serde_json::json;

#[test]
fn a_broker_and_nothing_else_is_enough() {
    let s = Settings::from_options("plant", "10.0.0.9", &json!(null)).unwrap();
    assert_eq!(
        (s.broker.host.as_str(), s.broker.port, s.broker.tls),
        ("10.0.0.9", 1883, false)
    );
    assert_eq!(s.host_id, "clasp-plant");
    assert_eq!(s.client_id, "clasp-plant");
    assert_eq!(s.namespace, "/sparkplug");
    assert!(s.groups.is_empty());
    assert!(!s.writes && s.rebirth);
    assert_eq!(s.keep_alive, Duration::from_secs(30));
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
    assert_eq!(s.broker.port, 8883);
    assert!(s.writes && !s.rebirth);
    assert_eq!(s.namespace, "/plant");
    let refused = |options| Settings::from_options("p", "broker", &options).unwrap_err();
    assert!(refused(json!({"points": []})).contains("is not an option"));
    assert!(refused(json!({"group": "a/b"})).contains("must not"));
    assert!(refused(json!({"keep_alive": 1})).contains("5 to 3600"));
    assert!(refused(json!({"writes": "yes"})).contains("true or false"));
    assert!(refused(json!({"tls_ca": "/x.pem"})).contains("needs a TLS broker"));
}
