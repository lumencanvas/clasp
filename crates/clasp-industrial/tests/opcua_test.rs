//! The OPC UA gateway against an OPC UA server in this process: values
//! through subscriptions, their quality, writes in the node's own type, a
//! server that goes away and comes back, and certificates pinned on first
//! use.

#![cfg(feature = "opcua")]

use clasp_bridge::{Bridge, BridgeEvent, BridgeSpec};
use clasp_core::{Message, SetMessage, Value};
use serde_json::json;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use ua::nodes::{Variable, VariableBuilder};
use ua::server::diagnostics::NamespaceMetadata;
use ua::server::node_manager::memory::{simple_node_manager, SimpleNodeManager};
use ua::server::{
    ServerBuilder, ServerEndpoint, ServerHandle, ServerUserToken, ANONYMOUS_USER_TOKEN_ID,
};
use ua::types::{DataTypeId, DataValue, NodeId, StatusCode};

const NS: &str = "urn:clasp:test:plant";

/// An OPC UA server with a few nodes under `Line1`.
struct Plant {
    handle: ServerHandle,
    manager: Arc<SimpleNodeManager>,
    ns: u16,
    task: JoinHandle<()>,
}

impl Plant {
    fn start(port: u16, pki: &Path, secure: bool) -> Plant {
        let tokens = [ANONYMOUS_USER_TOKEN_ID.to_string(), "op".to_string()];
        let mut builder = ServerBuilder::new()
            .application_name("clasp test plant")
            .application_uri("urn:clasp:test:plant-server")
            .host("127.0.0.1")
            .port(port)
            .pki_dir(pki)
            .create_sample_keypair(true)
            .trust_client_certs(true)
            .add_user_token("op", ServerUserToken::user_pass("op", "open-sesame"))
            .add_endpoint("none", ServerEndpoint::new_none("/", &tokens))
            .discovery_urls(vec!["/".to_owned()])
            .with_node_manager(simple_node_manager(
                NamespaceMetadata {
                    namespace_uri: NS.into(),
                    ..Default::default()
                },
                "plant",
            ));
        if secure {
            builder = builder.add_endpoint(
                "secure",
                ServerEndpoint::new_basic256sha256_sign_encrypt("/", &tokens),
            );
        }
        let (server, handle) = builder.build().unwrap();
        let manager = handle
            .node_managers()
            .get_of_type::<SimpleNodeManager>()
            .unwrap();
        let ns = handle.get_namespace_index(NS).unwrap();
        {
            let space = manager.address_space();
            let mut space = space.write();
            let line = NodeId::new(ns, "Line1");
            space.add_folder(&line, "Line1", "Line1", &NodeId::objects_folder_id());
            let id = |name: &str| NodeId::new(ns, name);
            space.add_variables(
                vec![
                    Variable::new(&id("Temp"), "Temp", "Temp", 21.5f32),
                    Variable::new(&id("Name"), "Name", "Name", "press-1"),
                ],
                &line,
            );
            VariableBuilder::new(&id("SP"), "SP", "SP")
                .value(500u16)
                .data_type(DataTypeId::UInt16)
                .writable()
                .organized_by(line.clone())
                .insert(&mut *space);
            VariableBuilder::new(&id("Run"), "Run", "Run")
                .value(true)
                .data_type(DataTypeId::Boolean)
                .writable()
                .organized_by(line.clone())
                .insert(&mut *space);
        }
        let task = tokio::spawn(async move {
            let _ = server.run().await;
        });
        Plant {
            handle,
            manager,
            ns,
            task,
        }
    }

    fn set(&self, name: &str, value: DataValue) {
        self.manager
            .set_value(
                self.handle.subscriptions(),
                &NodeId::new(self.ns, name),
                None,
                value,
            )
            .unwrap();
    }

    async fn stop(self) {
        self.handle.cancel();
        let _ = self.task.await;
    }
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

struct Seen {
    events: mpsc::Receiver<BridgeEvent>,
    values: HashMap<String, Value>,
    errors: Vec<String>,
}

impl Seen {
    fn new(events: mpsc::Receiver<BridgeEvent>) -> Seen {
        Seen {
            events,
            values: HashMap::new(),
            errors: Vec::new(),
        }
    }

    async fn until(&mut self, check: impl Fn(&Seen) -> bool) -> bool {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        while !check(self) {
            let Ok(Some(event)) = tokio::time::timeout_at(deadline, self.events.recv()).await
            else {
                return false;
            };
            match event {
                BridgeEvent::ToClasp(message) => {
                    let sets = match *message {
                        Message::Set(set) => vec![Message::Set(set)],
                        Message::Bundle(bundle) => bundle.messages,
                        _ => vec![],
                    };
                    for message in sets {
                        if let Message::Set(set) = message {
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

    fn get(&self, address: &str) -> Option<&Value> {
        self.values.get(address)
    }

    fn status(&self, field: &str) -> Option<String> {
        match self.values.get("/press/_status") {
            Some(Value::Map(map)) => match map.get(field) {
                Some(Value::String(s)) => Some(s.clone()),
                _ => None,
            },
            _ => None,
        }
    }

    fn state(&self) -> Option<String> {
        self.status("state")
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

fn bridge(port: u16, options: serde_json::Value) -> Box<dyn Bridge> {
    clasp_industrial::create_bridge(BridgeSpec {
        id: "press".into(),
        protocol: "opcua".into(),
        addr: format!("127.0.0.1:{port}"),
        options: Some(options),
        ..Default::default()
    })
    .unwrap()
}

fn text(s: &str) -> Value {
    Value::String(s.into())
}

#[tokio::test]
async fn an_opcua_server_streams_values_takes_writes_and_comes_back() {
    let dir = tempfile::tempdir().unwrap();
    let port = free_port();
    let plant = Plant::start(port, &dir.path().join("server"), false);
    let by_uri = |name: &str| format!("nsu={NS};s={name}");
    let mut bridge = bridge(
        port,
        json!({
            "namespace": "/press",
            "interval_ms": 100,
            "writes": true,
            "timeout_ms": 2000,
            "pki_dir": dir.path().join("client"),
            "points": [
                {"name": "temp", "source": by_uri("Temp"), "unit": "C"},
                {"name": "sp", "source": format!("ns={};s=SP", plant.ns), "access": "rw",
                 "range": [0, 1500]},
                {"name": "run", "source": by_uri("Run"), "access": "rw"},
                {"name": "name", "source": by_uri("Name")},
                {"name": "locked", "source": by_uri("Temp"), "access": "write"},
                {"name": "gone", "source": by_uri("Gone")},
                {"name": "elsewhere", "source": "nsu=urn:nobody;s=X"}
            ]
        }),
    );
    assert!(!bridge.sends_held_values());
    let mut seen = Seen::new(bridge.start().await.unwrap());

    assert!(
        seen.until(|s| s.state().as_deref() == Some("up")
            && s.get("/press/temp").is_some()
            && s.get("/press/sp").is_some()
            && s.get("/press/run").is_some()
            && s.get("/press/name").is_some()
            && s.get("/press/_quality/gone").is_some()
            && s.get("/press/_quality/elsewhere").is_some())
            .await,
        "{:?}",
        seen.values
    );
    assert_eq!(seen.get("/press/temp"), Some(&Value::Float(21.5)));
    assert_eq!(seen.get("/press/sp"), Some(&Value::Int(500)));
    assert_eq!(seen.get("/press/run"), Some(&Value::Bool(true)));
    assert_eq!(seen.get("/press/name"), Some(&text("press-1")));
    assert_eq!(
        seen.get("/press/_quality/gone"),
        Some(&text("BadNodeIdUnknown"))
    );
    assert_eq!(
        seen.get("/press/_quality/elsewhere"),
        Some(&text("the server has no namespace urn:nobody"))
    );
    // Nothing was polled: the values came from the subscription.
    assert!(
        !dir.path().join("client").exists(),
        "no identity without security"
    );

    // Changes the server makes, and an uncertain value.
    plant.set("Temp", DataValue::new_now(22.25f32));
    assert!(
        seen.until(|s| s.get("/press/temp") == Some(&Value::Float(22.25)))
            .await
    );
    plant.set(
        "Temp",
        DataValue::new_now_status(23.5f32, StatusCode::UncertainLastUsableValue),
    );
    assert!(
        seen.until(|s| s.get("/press/temp") == Some(&Value::Float(23.5))
            && s.get("/press/_quality/temp") == Some(&text("UncertainLastUsableValue")))
            .await,
        "{:?}",
        seen.values
    );

    // A float written to a UInt16 node goes as a UInt16.
    bridge
        .send(set("/press/sp", Value::Float(900.0)))
        .await
        .unwrap();
    bridge
        .send(set("/press/run", Value::Bool(false)))
        .await
        .unwrap();
    assert!(
        seen.until(|s| s.get("/press/sp") == Some(&Value::Int(900))
            && s.get("/press/run") == Some(&Value::Bool(false)))
            .await,
        "{:?} {:?}",
        seen.values,
        seen.errors
    );
    // The server refuses a node it does not let us write.
    bridge
        .send(set("/press/locked", Value::Float(1.0)))
        .await
        .unwrap();
    assert!(
        seen.until(|s| s
            .errors
            .iter()
            .any(|e| e.contains("locked") && e.contains("Bad")))
            .await,
        "{:?}",
        seen.errors
    );

    // The server goes away and comes back.
    plant.stop().await;
    assert!(seen.until(|s| s.state().as_deref() == Some("down")).await);
    let plant = Plant::start(port, &dir.path().join("server"), false);
    assert!(
        seen.until(
            |s| s.state().as_deref() == Some("up") && s.get("/press/sp") == Some(&Value::Int(500))
        )
        .await,
        "{:?}",
        seen.values
    );
    plant.set("Temp", DataValue::new_now(30.0f32));
    assert!(
        seen.until(|s| s.get("/press/temp") == Some(&Value::Float(30.0)))
            .await
    );
    bridge.stop().await.unwrap();
    plant.stop().await;
}

#[tokio::test]
async fn a_secured_server_is_trusted_on_first_use_and_a_changed_one_refused() {
    let dir = tempfile::tempdir().unwrap();
    let port = free_port();
    let plant = Plant::start(port, &dir.path().join("server-a"), true);
    let options = json!({
        "namespace": "/press",
        "interval_ms": 100,
        "timeout_ms": 5000,
        "security_policy": "Basic256Sha256",
        "username": "op",
        "password": "open-sesame",
        "pki_dir": dir.path().join("client"),
        "points": [{"name": "temp", "source": format!("nsu={NS};s=Temp")}]
    });
    let mut first = bridge(port, options.clone());
    let mut seen = Seen::new(first.start().await.unwrap());
    assert!(
        seen.until(|s| s.state().as_deref() == Some("up")
            && s.get("/press/temp") == Some(&Value::Float(21.5)))
            .await,
        "{:?}",
        seen.values
    );
    let pinned = dir
        .path()
        .join("client")
        .join("pinned")
        .join(format!("127.0.0.1_{port}.der"));
    assert!(pinned.exists());
    first.stop().await.unwrap();
    plant.stop().await;

    // Another server on the same endpoint, with a certificate of its own.
    let plant = Plant::start(port, &dir.path().join("server-b"), true);
    let mut second = bridge(port, options.clone());
    let mut seen = Seen::new(second.start().await.unwrap());
    assert!(
        seen.until(|s| s
            .status("error")
            .is_some_and(|e| e.contains("changed since it was first trusted")))
            .await,
        "{:?}",
        seen.values
    );
    second.stop().await.unwrap();

    // A wrong password is said plainly.
    std::fs::remove_file(&pinned).unwrap();
    let mut wrong = options.clone();
    wrong["password"] = json!("nope");
    let mut third = bridge(port, wrong);
    let mut seen = Seen::new(third.start().await.unwrap());
    assert!(
        seen.until(|s| s
            .status("error")
            .is_some_and(|e| e.contains("refused the user name or password")))
            .await,
        "{:?}",
        seen.values
    );
    third.stop().await.unwrap();
    plant.stop().await;
}
