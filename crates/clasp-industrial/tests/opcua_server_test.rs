//! The OPC UA server bridge, read and written by the OPC UA gateway: what
//! a SCADA client sees of a router's params, their quality, and its writes.

#![cfg(feature = "opcua-server")]

use clasp_bridge::{Bridge, BridgeEvent, BridgeSpec};
use clasp_core::{Message, SetMessage, Value};
use serde_json::json;
use std::collections::HashMap;
use std::time::Duration;
use tokio::sync::mpsc;

struct Seen {
    events: mpsc::Receiver<BridgeEvent>,
    values: HashMap<String, Value>,
}

impl Seen {
    fn new(events: mpsc::Receiver<BridgeEvent>) -> Seen {
        Seen {
            events,
            values: HashMap::new(),
        }
    }

    async fn until(&mut self, what: &str, check: impl Fn(&Seen) -> bool) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        while !check(self) {
            let Ok(Some(event)) = tokio::time::timeout_at(deadline, self.events.recv()).await
            else {
                panic!("waited for {what}; have {:#?}", self.values);
            };
            let BridgeEvent::ToClasp(message) = event else {
                continue;
            };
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

    fn get(&self, address: &str) -> Option<&Value> {
        self.values.get(address)
    }

    fn status(&self, namespace: &str, field: &str) -> Option<Value> {
        match self.values.get(&format!("{namespace}/_status")) {
            Some(Value::Map(map)) => map.get(field).cloned(),
            _ => None,
        }
    }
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

/// Where the server named `scada` serving `/plant` says its status.
const SERVED: &str = "/plant/_opcua-server/scada";

fn text(s: &str) -> Value {
    Value::String(s.into())
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn bridge(protocol: &str, id: &str, addr: String, options: serde_json::Value) -> Box<dyn Bridge> {
    clasp_industrial::create_bridge(BridgeSpec {
        id: id.into(),
        protocol: protocol.into(),
        addr,
        options: Some(options),
        ..Default::default()
    })
    .unwrap()
}

fn node(address: &str) -> String {
    format!("nsu=urn:clasp;s={address}")
}

#[tokio::test]
async fn params_are_served_with_their_quality_and_take_writes() {
    let pki = tempfile::tempdir().unwrap();
    let port = free_port();
    let mut server = bridge(
        "opcua-server",
        "scada",
        format!("127.0.0.1:{port}"),
        json!({
            "namespace": "/plant",
            "writes": true,
            "pki_dir": pki.path().join("server"),
        }),
    );
    let mut router = Seen::new(server.start().await.unwrap());
    router
        .until("the server's status", |s| {
            s.status(SERVED, "state") == Some(text("up"))
        })
        .await;
    assert_eq!(
        router.status(SERVED, "endpoint"),
        Some(text(&format!("opc.tcp://127.0.0.1:{port}/")))
    );

    // What the router holds, and a gateway's quality beside it.
    for (address, value) in [
        ("/plant/line1/temp", Value::Float(21.5)),
        ("/plant/line1/run", Value::Bool(true)),
        ("/plant/line1/setpoint", Value::Int(500)),
        ("/plant/line1/mode", Value::Int(2)),
        ("/plant/mode", text("auto")),
        ("/plant/press/_quality/spare", text("out of service")),
        ("/plant/press/_quality/gone", text("no such object")),
        ("/plant/press/spare", Value::Float(0.0)),
        ("/plant/press/gone", Value::Float(5.0)),
        ("/plant/press/ok", Value::Float(7.0)),
        ("/plant/mixer/speed", Value::Float(40.0)),
        ("/elsewhere/temp", Value::Float(1.0)),
    ] {
        server.send(set(address, value)).await.unwrap();
    }
    // A gateway that is down from the first, its status after its points.
    tokio::time::sleep(Duration::from_millis(50)).await;
    server
        .send(set(
            "/plant/mixer/_status",
            Value::Map(HashMap::from([("state".to_string(), text("down"))])),
        ))
        .await
        .unwrap();
    server
        .send(set(
            "/plant/press/_status",
            Value::Map(HashMap::from([
                ("state".to_string(), text("up")),
                ("doubtful".to_string(), Value::Array(vec![text("spare")])),
            ])),
        ))
        .await
        .unwrap();

    let points = json!([
        { "name": "temp", "source": node("/plant/line1/temp") },
        { "name": "run", "source": node("/plant/line1/run"), "access": "readwrite" },
        { "name": "setpoint", "source": node("/plant/line1/setpoint"), "access": "readwrite" },
        { "name": "mode", "source": node("/plant/mode") },
        { "name": "step", "source": node("/plant/line1/mode"), "access": "readwrite" },
        { "name": "spare", "source": node("/plant/press/spare") },
        { "name": "gone", "source": node("/plant/press/gone") },
        { "name": "ok", "source": node("/plant/press/ok") },
        { "name": "mixer", "source": node("/plant/mixer/speed") },
        { "name": "elsewhere", "source": node("/elsewhere/temp") },
        { "name": "status", "source": node("/plant/press/_status") },
    ]);
    let mut client = bridge(
        "opcua",
        "client",
        format!("opc.tcp://127.0.0.1:{port}/"),
        json!({
            "namespace": "/seen",
            "points": points,
            "writes": true,
            "interval_ms": 100,
            "pki_dir": pki.path().join("client"),
        }),
    );
    let mut seen = Seen::new(client.start().await.unwrap());
    seen.until("the values", |s| {
        s.get("/seen/temp") == Some(&Value::Float(21.5))
            && s.get("/seen/mode") == Some(&text("auto"))
            && s.get("/seen/_quality/gone").is_some()
            && s.get("/seen/_quality/spare").is_some()
            && s.get("/seen/_quality/elsewhere").is_some()
            && s.get("/seen/_quality/mixer").is_some()
    })
    .await;
    assert_eq!(seen.get("/seen/mixer"), Some(&Value::Float(40.0)));
    assert_eq!(
        seen.get("/seen/_quality/mixer"),
        Some(&text("UncertainLastUsableValue"))
    );
    assert_eq!(seen.get("/seen/run"), Some(&Value::Bool(true)));
    // Every number a Double.
    assert_eq!(seen.get("/seen/setpoint"), Some(&Value::Float(500.0)));
    assert_eq!(seen.get("/seen/step"), Some(&Value::Float(2.0)));
    assert_eq!(seen.get("/seen/ok"), Some(&Value::Float(7.0)));
    // In doubt: read, and Uncertain.
    assert_eq!(seen.get("/seen/spare"), Some(&Value::Float(0.0)));
    assert_eq!(seen.get("/seen/_quality/spare"), Some(&text("Uncertain")));
    assert_eq!(seen.get("/seen/_quality/gone"), Some(&text("Bad")));
    // Outside the namespace, and a gateway's own, are not served.
    assert_eq!(
        seen.get("/seen/_quality/elsewhere"),
        Some(&text("BadNodeIdUnknown"))
    );
    assert_eq!(
        seen.get("/seen/_quality/status"),
        Some(&text("BadNodeIdUnknown"))
    );

    // A change reaches the subscribed client, the same type or not.
    server
        .send(set("/plant/line1/setpoint", Value::Float(512.5)))
        .await
        .unwrap();
    server
        .send(set("/plant/line1/temp", Value::Float(22.0)))
        .await
        .unwrap();
    seen.until("the changes", |s| {
        s.get("/seen/temp") == Some(&Value::Float(22.0))
            && s.get("/seen/setpoint") == Some(&Value::Float(512.5))
    })
    .await;

    // The gateway goes down: its points are its last values, in doubt.
    server
        .send(set(
            "/plant/press/_status",
            Value::Map(HashMap::from([("state".to_string(), text("down"))])),
        ))
        .await
        .unwrap();
    seen.until("the gateway down", |s| {
        s.get("/seen/_quality/ok") == Some(&text("UncertainLastUsableValue"))
    })
    .await;

    // A client's write reaches the router, and the server holds it.
    client
        .send(set("/seen/run", Value::Bool(false)))
        .await
        .unwrap();
    client
        .send(set("/seen/setpoint", Value::Float(480.0)))
        .await
        .unwrap();
    client.send(set("/seen/step", Value::Int(3))).await.unwrap();
    router
        .until("the writes", |s| {
            s.get("/plant/line1/run") == Some(&Value::Bool(false))
                && s.get("/plant/line1/setpoint") == Some(&Value::Float(480.0))
                // A whole number to a param that held one.
                && s.get("/plant/line1/mode") == Some(&Value::Int(3))
        })
        .await;
    seen.until("the written values back", |s| {
        s.get("/seen/run") == Some(&Value::Bool(false))
            && s.get("/seen/setpoint") == Some(&Value::Float(480.0))
    })
    .await;
    router
        .until("the writes counted", |s| {
            s.status(SERVED, "writes") == Some(Value::Int(3))
        })
        .await;
    assert_eq!(router.status(SERVED, "points"), Some(Value::Int(9)));
    // Its status is its own, never in place of a gateway's.
    assert_eq!(router.get("/plant/_status"), None);
    assert_eq!(router.get("/plant/press/_status"), None);

    client.stop().await.unwrap();
    server.stop().await.unwrap();
    assert!(!server.is_running());
}

#[tokio::test]
async fn without_writes_a_client_cannot_write() {
    let pki = tempfile::tempdir().unwrap();
    let port = free_port();
    let mut server = bridge(
        "opcua-server",
        "scada",
        format!("127.0.0.1:{port}"),
        json!({ "namespace": "/plant", "pki_dir": pki.path().join("server") }),
    );
    let mut router = Seen::new(server.start().await.unwrap());
    server
        .send(set("/plant/setpoint", Value::Int(500)))
        .await
        .unwrap();
    let mut client = bridge(
        "opcua",
        "client",
        format!("opc.tcp://127.0.0.1:{port}/"),
        json!({
            "namespace": "/seen",
            "points": [{ "name": "setpoint", "source": node("/plant/setpoint"), "access": "readwrite" }],
            "writes": true,
            "pki_dir": pki.path().join("client"),
        }),
    );
    let mut seen = Seen::new(client.start().await.unwrap());
    seen.until("the value", |s| {
        s.get("/seen/setpoint") == Some(&Value::Float(500.0))
    })
    .await;
    client
        .send(set("/seen/setpoint", Value::Int(1)))
        .await
        .unwrap();
    seen.until("the refusal", |s| {
        s.status("/seen", "refused") == Some(Value::Int(1))
    })
    .await;
    let Some(Value::Map(last)) = seen.status("/seen", "last_write") else {
        panic!("no last write")
    };
    let why = format!("{:?}", last.get("why"));
    assert!(
        why.contains("BadNotWritable") || why.contains("not writable"),
        "{why}"
    );
    // Nothing reached the router.
    tokio::time::sleep(Duration::from_millis(300)).await;
    while let Ok(event) = router.events.try_recv() {
        if let BridgeEvent::ToClasp(message) = event {
            assert!(
                !format!("{message:?}").contains("\"/plant/setpoint\""),
                "{message:?}"
            );
        }
    }
    client.stop().await.unwrap();
    server.stop().await.unwrap();
}

#[tokio::test]
async fn a_port_in_use_is_said_at_start() {
    let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = taken.local_addr().unwrap().port();
    let mut server = bridge(
        "opcua-server",
        "scada",
        format!("127.0.0.1:{port}"),
        json!({ "namespace": "/plant" }),
    );
    let e = server.start().await.unwrap_err().to_string();
    assert!(
        e.contains(&format!("cannot listen on 127.0.0.1:{port}")),
        "{e}"
    );
}

#[tokio::test]
async fn encrypted_with_a_user_and_nobody_else() {
    let pki = tempfile::tempdir().unwrap();
    let port = free_port();
    let mut server = bridge(
        "opcua-server",
        "scada",
        format!("127.0.0.1:{port}"),
        json!({
            "namespace": "/plant",
            "security": "encrypt",
            "username": "scada",
            "password": "test-only-pw",
            "trust_clients": true,
            "pki_dir": pki.path().join("server"),
        }),
    );
    let _router = Seen::new(server.start().await.unwrap());
    server
        .send(set("/plant/temp", Value::Float(21.5)))
        .await
        .unwrap();
    let client = |password: &str, dir: &str| {
        bridge(
            "opcua",
            "client",
            format!("opc.tcp://127.0.0.1:{port}/"),
            json!({
                "namespace": "/seen",
                "points": [{ "name": "temp", "source": node("/plant/temp") }],
                "security_policy": "Basic256Sha256",
                "username": "scada",
                "password": password,
                "trust": "any",
                "pki_dir": pki.path().join(dir),
            }),
        )
    };
    // Anonymous, and in the open: no endpoint takes it.
    let mut open = bridge(
        "opcua",
        "client",
        format!("opc.tcp://127.0.0.1:{port}/"),
        json!({
            "namespace": "/seen",
            "points": [{ "name": "temp", "source": node("/plant/temp") }],
            "pki_dir": pki.path().join("open"),
        }),
    );
    let mut turned_away = Seen::new(open.start().await.unwrap());
    turned_away
        .until("the open client turned away", |s| {
            s.status("/seen", "state") == Some(text("down"))
        })
        .await;
    assert_eq!(turned_away.get("/seen/temp"), None);
    open.stop().await.unwrap();

    let mut wrong = client("not-it", "wrong");
    let mut refused = Seen::new(wrong.start().await.unwrap());
    refused
        .until("the refusal", |s| {
            s.status("/seen", "state") == Some(text("down"))
        })
        .await;
    assert_eq!(refused.get("/seen/temp"), None);
    let why = format!("{:?}", refused.status("/seen", "error"));
    assert!(why.contains("refused the user name or password"), "{why}");
    wrong.stop().await.unwrap();

    let mut right = client("test-only-pw", "right");
    let mut seen = Seen::new(right.start().await.unwrap());
    seen.until("the value", |s| {
        s.get("/seen/temp") == Some(&Value::Float(21.5))
    })
    .await;
    right.stop().await.unwrap();
    server.stop().await.unwrap();
}

#[tokio::test]
async fn served_on_ipv6() {
    let Ok(probe) = std::net::TcpListener::bind("[::1]:0") else {
        return; // No IPv6 here.
    };
    let port = probe.local_addr().unwrap().port();
    drop(probe);
    let pki = tempfile::tempdir().unwrap();
    let mut server = bridge(
        "opcua-server",
        "scada",
        format!("[::1]:{port}"),
        json!({ "namespace": "/plant", "pki_dir": pki.path().join("server") }),
    );
    let _router = Seen::new(server.start().await.unwrap());
    server
        .send(set("/plant/temp", Value::Float(21.5)))
        .await
        .unwrap();
    let mut client = bridge(
        "opcua",
        "client",
        format!("opc.tcp://[::1]:{port}/"),
        json!({
            "namespace": "/seen",
            "points": [{ "name": "temp", "source": node("/plant/temp") }],
            "pki_dir": pki.path().join("client"),
        }),
    );
    let mut seen = Seen::new(client.start().await.unwrap());
    seen.until("the value over IPv6", |s| {
        s.get("/seen/temp") == Some(&Value::Float(21.5))
    })
    .await;
    client.stop().await.unwrap();
    server.stop().await.unwrap();
}
