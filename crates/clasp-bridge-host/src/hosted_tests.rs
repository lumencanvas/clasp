use super::*;
use serde_json::json;

fn bridge(value: serde_json::Value) -> HostedBridge {
    serde_json::from_value(value).unwrap()
}

#[test]
fn a_bridge_reads_with_defaults_and_writes_back_the_same() {
    let b = bridge(json!({"id": "desk", "protocol": "osc"}));
    assert!(b.enabled);
    assert_eq!(b.address().unwrap(), "0.0.0.0:9000");
    let spec = b.spec().unwrap();
    assert_eq!(
        (spec.target.as_str(), spec.addr.as_str()),
        ("clasp", "0.0.0.0:9000")
    );
    assert_eq!(
        serde_json::to_value(&b).unwrap(),
        json!({"id": "desk", "protocol": "osc"})
    );

    let b = bridge(
        json!({"id": "desk", "protocol": "osc", "output": "10.0.0.2:8000", "enabled": false}),
    );
    let spec = b.spec().unwrap();
    assert_eq!(
        (spec.target.as_str(), spec.target_addr.as_str()),
        ("osc", "10.0.0.2:8000")
    );
    assert_eq!(serde_json::to_value(&b).unwrap()["enabled"], false);

    assert!(serde_json::from_value::<HostedBridge>(
        json!({"id": "x", "protocol": "osc", "typo": 1})
    )
    .is_err());
}

#[test]
fn check_refuses_what_cannot_run() {
    for (value, says) in [
        (json!({"id": "Desk", "protocol": "osc"}), "must be 1 to 40"),
        (json!({"id": "", "protocol": "osc"}), "must be 1 to 40"),
        (json!({"id": "a", "protocol": "telex"}), "no telex bridge"),
        (json!({"id": "a", "protocol": "dmx"}), "needs an address"),
        (
            json!({"id": "a", "protocol": "mqtt", "output": "x"}),
            "take an output",
        ),
        (
            json!({"id": "a", "protocol": "dmx", "addr": "/dev/x", "options": {"interface": "nope"}}),
            "Unknown DMX interface",
        ),
    ] {
        let err = bridge(value.clone()).check().unwrap_err().to_string();
        assert!(err.contains(says), "{value}: {err}");
    }
    assert!(bridge(json!({"id": "desk-1", "protocol": "osc"}))
        .check()
        .is_ok());

    let twice = vec![
        bridge(json!({"id": "a", "protocol": "osc"})),
        bridge(json!({"id": "a", "protocol": "mqtt"})),
    ];
    assert!(check_all(&twice)
        .unwrap_err()
        .to_string()
        .contains("two bridges"));
}

#[test]
fn reach_says_what_a_bridge_opens() {
    let osc = bridge(json!({"id": "a", "protocol": "osc", "output": "10.0.0.2:8000"})).reach();
    assert_eq!(osc.listens.as_deref(), Some("udp 0.0.0.0:9000"));
    assert!(osc.every_interface && !osc.clients_write);
    assert_eq!(osc.sends.as_deref(), Some("10.0.0.2:8000"));

    let ws = bridge(json!({"id": "a", "protocol": "websocket"})).reach();
    assert_eq!(ws.listens.as_deref(), Some("tcp 127.0.0.1:8080"));
    assert!(!ws.every_interface && ws.clients_write);
    let ws = bridge(json!({"id": "a", "protocol": "websocket", "addr": "ws://h:1", "options": {"mode": "client"}})).reach();
    assert_eq!(ws.connects.as_deref(), Some("ws://h:1"));

    let mqtt = bridge(json!({"id": "a", "protocol": "mqtt"})).reach();
    assert_eq!(mqtt.connects.as_deref(), Some("localhost:1883"));
    let dmx = bridge(json!({"id": "a", "protocol": "dmx", "addr": "/dev/ttyUSB0"})).reach();
    assert_eq!(dmx.device.as_deref(), Some("/dev/ttyUSB0"));

    // A PubSub group shares its port; a unicast address and a broker do not.
    let group = bridge(json!({"id": "a", "protocol": "opcua-pubsub"})).reach();
    assert_eq!(group.listens.as_deref(), Some("multicast 239.0.0.1:4840"));
    assert!(group.every_interface);
    assert!(crate::clashes::port_taken(&group).is_none());
    let one =
        bridge(json!({"id": "a", "protocol": "opcua-pubsub", "addr": "127.0.0.1:4841"})).reach();
    assert_eq!(one.listens.as_deref(), Some("udp 127.0.0.1:4841"));
    assert!(!one.every_interface);
    let broker =
        bridge(json!({"id": "a", "protocol": "opcua-pubsub", "addr": "mqtt://broker:1883"}))
            .reach();
    assert_eq!(broker.connects.as_deref(), Some("mqtt://broker:1883"));
}

#[test]
fn the_file_round_trips_and_is_private() {
    let dir = std::env::temp_dir().join(format!("clasp-bridges-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("bridges.json");
    assert_eq!(BridgesFile::read(&path).unwrap(), BridgesFile::default());
    let file = BridgesFile {
        bridges: vec![bridge(
            json!({"id": "a", "protocol": "mqtt", "options": {"password": "p"}}),
        )],
    };
    file.write(&path).unwrap();
    assert_eq!(BridgesFile::read(&path).unwrap(), file);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    std::fs::write(&path, "{not json").unwrap();
    assert!(BridgesFile::read(&path).is_err());
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A Modbus bridge is checked down to its points before anything opens.
#[cfg(feature = "modbus")]
#[test]
fn a_modbus_bridge_is_checked_point_by_point() {
    let bridge = |points: serde_json::Value| HostedBridge {
        id: "press".into(),
        label: None,
        protocol: "modbus".into(),
        addr: Some("10.0.0.5".into()),
        output: None,
        options: serde_json::json!({"namespace": "/press", "points": points})
            .as_object()
            .unwrap()
            .clone(),
        enabled: true,
    };
    bridge(serde_json::json!([{"name": "count", "source": "40001"}]))
        .check()
        .unwrap();
    let wrong = bridge(serde_json::json!([{"name": "count", "source": "50001"}]))
        .check()
        .unwrap_err()
        .to_string();
    assert!(
        wrong.contains("count") && wrong.contains("50001"),
        "{wrong}"
    );
    let reach = bridge(serde_json::json!([])).reach();
    assert_eq!(reach.connects.as_deref(), Some("10.0.0.5"));
    assert!(crate::protocols().iter().any(|p| p.name == "modbus"));
}

/// An OPC UA bridge's nodes are checked, and a secured one says where its
/// certificates go.
#[cfg(feature = "opcua")]
#[test]
fn an_opcua_bridge_is_checked_and_says_where_its_certificates_go() {
    let bridge = |options: serde_json::Value| HostedBridge {
        id: "line".into(),
        label: None,
        protocol: "opcua".into(),
        addr: Some("opc.tcp://10.0.0.7:4840".into()),
        output: None,
        options: options.as_object().unwrap().clone(),
        enabled: true,
    };
    let points = serde_json::json!([{"name": "temp", "source": "ns=2;s=Temp"}]);
    let open = bridge(serde_json::json!({"points": points}));
    open.check().unwrap();
    assert_eq!(
        open.reach().connects.as_deref(),
        Some("opc.tcp://10.0.0.7:4840")
    );
    assert_eq!(open.reach().files, None);
    let secured = bridge(serde_json::json!({
        "points": points,
        "security_policy": "Basic256Sha256",
    }));
    assert_eq!(secured.reach().files.as_deref(), Some("pki/opcua"));
    let wrong = bridge(serde_json::json!({"points": [{"name": "temp", "source": "Temp"}]}))
        .check()
        .unwrap_err()
        .to_string();
    assert!(
        wrong.contains("temp") && wrong.contains("node id"),
        "{wrong}"
    );
    assert!(crate::protocols().iter().any(|p| p.name == "opcua"));
}

/// Only a device that describes itself is looked through, connecting as
/// the bridge would, before it has points.
#[cfg(feature = "opcua")]
#[tokio::test]
async fn only_an_opcua_server_is_looked_through() {
    let protocols = crate::protocols();
    let browses = |name: &str| protocols.iter().any(|p| p.name == name && p.browses);
    assert!(browses("opcua"));
    assert!(!browses("osc"));
    let desk = bridge(json!({"id": "desk", "protocol": "osc"}));
    let refused = crate::browse(&desk, None).await.unwrap_err();
    assert!(refused.contains("cannot look through"), "{refused}");
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let line = bridge(json!({
        "id": "line",
        "protocol": "opcua",
        "addr": format!("127.0.0.1:{port}"),
        "options": {"timeout_ms": 200},
    }));
    let gone = crate::browse(&line, None).await.unwrap_err();
    assert!(gone.contains(&format!("127.0.0.1:{port}")), "{gone}");
}

#[cfg(feature = "opcua-server")]
#[test]
fn an_opcua_server_listens_here_and_says_what_it_lets_in() {
    let server = |options: serde_json::Value| HostedBridge {
        id: "scada".into(),
        label: None,
        protocol: "opcua-server".into(),
        addr: None,
        output: None,
        options: options.as_object().unwrap().clone(),
        enabled: true,
    };
    let quiet = server(json!({"namespace": "/plant"}));
    quiet.check().unwrap();
    let reach = quiet.reach();
    // This machine only, unless told otherwise.
    assert_eq!(reach.listens.as_deref(), Some("tcp 127.0.0.1:4840"));
    assert!(!reach.every_interface && !reach.clients_write);
    assert_eq!(reach.files.as_deref(), Some("pki/opcua-server/scada"));
    let open = server(json!({"namespace": "/plant", "writes": true}));
    assert!(open.reach().clients_write);
    // It serves a namespace it is given, and never in the open with a password.
    let e = server(json!({})).check().unwrap_err().to_string();
    assert!(e.contains("namespace is required"), "{e}");
    let e = server(json!({"namespace": "/plant", "username": "a", "password": "b"}))
        .check()
        .unwrap_err()
        .to_string();
    assert!(e.contains("security to encrypt"), "{e}");
    // Not a gateway: it may serve a gateway's namespace.
    let plc = HostedBridge {
        id: "press".into(),
        label: None,
        protocol: "opcua".into(),
        addr: Some("opc.tcp://10.0.0.7:4840".into()),
        output: None,
        options: json!({"namespace": "/plant", "points": [{"name": "t", "source": "i=2258"}]})
            .as_object()
            .unwrap()
            .clone(),
        enabled: true,
    };
    assert_eq!(
        crate::namespace_taken(&quiet, std::slice::from_ref(&plc)),
        None
    );
}

/// An IEC 61850 bridge that saves the IED's files says where.
#[test]
fn an_iec61850_bridge_says_where_it_saves_files() {
    let bridge = |options: serde_json::Value| HostedBridge {
        id: "bay".into(),
        label: None,
        protocol: "iec61850".into(),
        addr: Some("10.0.0.9:102".into()),
        output: None,
        options: options.as_object().unwrap().clone(),
        enabled: true,
    };
    let only_said = bridge(serde_json::json!({"files": "COMTRADE"}));
    assert_eq!(only_said.reach().connects.as_deref(), Some("10.0.0.9:102"));
    assert_eq!(only_said.reach().files, None);
    let saved = bridge(serde_json::json!({"files": "COMTRADE", "files_to": "records/bay"}));
    assert_eq!(saved.reach().files.as_deref(), Some("records/bay"));
}

/// What BACnet, KNX routing and a Sparkplug edge open is said as it is.
#[test]
fn reach_says_listeners_and_writing_clients() {
    let bridge = |protocol: &str, addr: &str, options: serde_json::Value| HostedBridge {
        id: "b".into(),
        label: None,
        protocol: protocol.into(),
        addr: Some(addr.into()),
        output: None,
        options: options.as_object().unwrap().clone(),
        enabled: true,
    };
    let bacnet = bridge(
        "bacnet",
        "10.0.0.20",
        serde_json::json!({"local_port": 47808}),
    );
    assert_eq!(bacnet.reach().listens.as_deref(), Some("udp 0.0.0.0:47808"));
    assert!(bacnet.reach().every_interface);
    let any_port = bridge("bacnet", "10.0.0.20", serde_json::json!({}));
    assert_eq!(any_port.reach().listens, None);
    let knx = bridge(
        "knx",
        "192.168.1.5",
        serde_json::json!({"connection": "routing"}),
    );
    assert_eq!(
        knx.reach().listens.as_deref(),
        Some("multicast 224.0.23.12:3671 on 192.168.1.5")
    );
    assert_eq!(knx.reach().connects, None);
    let edge = bridge(
        "sparkplug-edge",
        "broker:1883",
        serde_json::json!({"writes": true}),
    );
    assert!(edge.reach().clients_write);
}

/// No protocol offers an option twice.
#[test]
fn each_option_is_offered_once() {
    for p in crate::protocols() {
        let mut keys: Vec<&str> = p.options.iter().map(|o| o.key).collect();
        let all = keys.len();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), all, "{} offers an option twice", p.name);
    }
}

/// What each industrial gateway takes is offered, except what is left out
/// of the form on purpose.
#[cfg(feature = "industrial")]
#[test]
fn each_gateway_option_is_offered() {
    // A file on the host: the points table does its work.
    const LEFT_OUT: &[&str] = &["points_csv"];
    // Common options that mean nothing to a gateway that is told of
    // changes or never writes.
    let unused = |protocol: &str, key: &str| match key {
        "interval_ms" | "groups" => matches!(
            protocol,
            "knx" | "iec104" | "iec61850-goose" | "can" | "j1939"
        ),
        "writes" => matches!(
            protocol,
            "mtconnect" | "opcua-pubsub" | "iec61850-goose" | "mbus"
        ),
        // Serial settings for RTU, framing for a TCP gateway.
        "baud" | "parity" | "data_bits" | "stop_bits" => protocol == "modbus",
        "framing" => protocol == "modbus-rtu",
        _ => false,
    };
    let mut missing = Vec::new();
    for p in crate::protocols() {
        if !clasp_industrial::protocols().contains(&p.name) {
            continue;
        }
        let offered: Vec<&str> = p.options.iter().map(|o| o.key).collect();
        for key in clasp_industrial::options(p.name) {
            if !offered.contains(&key) && !LEFT_OUT.contains(&key) && !unused(p.name, key) {
                missing.push(format!("{}: {key}", p.name));
            }
        }
    }
    assert!(missing.is_empty(), "not offered: {missing:#?}");
}
