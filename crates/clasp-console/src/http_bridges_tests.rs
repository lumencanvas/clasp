//! Bridges through the real routes, with a host that keeps them in memory:
//! who may see, restart and change them, and what is audited.

use std::sync::{Arc, Mutex};

use super::*;
use crate::{BridgeView, HostBridges};
use clasp_bridge_host::HostedBridge;

#[derive(Default)]
struct Kept {
    bridges: Mutex<Vec<HostedBridge>>,
    restarted: Mutex<Vec<String>>,
}

impl HostBridges for Kept {
    fn file(&self) -> Option<String> {
        Some("/var/lib/clasp/bridges.json".into())
    }

    fn list(&self) -> Vec<BridgeView> {
        let bridges = self.bridges.lock().unwrap();
        bridges
            .iter()
            .map(|b| BridgeView {
                settings: b.redacted(),
                status: None,
            })
            .collect()
    }

    fn save(&self, mut bridge: HostedBridge) -> Result<(), String> {
        let mut bridges = self.bridges.lock().unwrap();
        let old = bridges.iter().position(|b| b.id == bridge.id);
        bridge.keep_secrets_from(old.map(|i| &bridges[i]))?;
        if bridge.protocol == "telex" {
            return Err("this build has no telex bridge".into());
        }
        match old {
            Some(i) => bridges[i] = bridge,
            None => bridges.push(bridge),
        }
        Ok(())
    }

    fn keep_secrets(&self, bridge: &mut HostedBridge) -> Result<(), String> {
        let bridges = self.bridges.lock().unwrap();
        bridge.keep_secrets_from(bridges.iter().find(|b| b.id == bridge.id))
    }

    fn remove(&self, id: &str) -> Result<bool, String> {
        let mut bridges = self.bridges.lock().unwrap();
        let before = bridges.len();
        bridges.retain(|b| b.id != id);
        Ok(bridges.len() < before)
    }

    fn restart(&self, id: &str) -> bool {
        self.restarted.lock().unwrap().push(id.to_string());
        self.bridges.lock().unwrap().iter().any(|b| b.id == id)
    }
}

fn mqtt(password: Json) -> Json {
    json!({ "bridge": {
        "id": "broker", "protocol": "mqtt", "addr": "10.0.0.5:1883",
        "options": { "username": "stage", "password": password }
    }})
}

#[tokio::test]
async fn without_a_host_the_page_says_so() {
    let rig = rig("bridges-none");
    let admin = rig.admin().await;
    let view = rig.call("GET", "/api/bridges", Some(&admin), None).await;
    assert_eq!(view.status, StatusCode::OK);
    assert_eq!(view.body["hosting"], false);
    let save = rig
        .call(
            "POST",
            "/api/bridges/broker",
            Some(&admin),
            Some(mqtt(json!("p"))),
        )
        .await;
    assert_eq!(save.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn an_admin_changes_bridges_secrets_stay_hidden_and_an_operator_restarts() {
    let rig = rig("bridges-roles");
    let host = Arc::new(Kept::default());
    rig.console.use_bridges(host.clone());
    let admin = rig.admin().await;

    let saved = rig
        .call(
            "POST",
            "/api/bridges/broker",
            Some(&admin),
            Some(mqtt(json!("hunter2"))),
        )
        .await;
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.body);
    let view = rig.call("GET", "/api/bridges", Some(&admin), None).await;
    assert_eq!(view.body["hosting"], true);
    let shown = &view.body["bridges"][0]["settings"];
    assert_eq!(shown["options"]["password"], clasp_bridge_host::kept());
    assert!(!view.body.to_string().contains("hunter2"));

    // Checking and saving what the page showed keeps the password.
    let check = rig
        .call(
            "POST",
            "/api/bridge-check",
            Some(&admin),
            Some(json!({ "bridge": shown })),
        )
        .await;
    assert_eq!(check.status, StatusCode::OK, "{}", check.body);
    let again = json!({ "bridge": shown });
    let saved = rig
        .call("POST", "/api/bridges/broker", Some(&admin), Some(again))
        .await;
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.body);
    assert_eq!(
        host.bridges.lock().unwrap()[0].options["password"],
        "hunter2"
    );

    let wrong_id = rig
        .call(
            "POST",
            "/api/bridges/other",
            Some(&admin),
            Some(mqtt(json!("p"))),
        )
        .await;
    assert_eq!(wrong_id.status, StatusCode::BAD_REQUEST);
    let refused = rig
        .call(
            "POST",
            "/api/bridges/x",
            Some(&admin),
            Some(json!({"bridge": {"id": "x", "protocol": "telex"}})),
        )
        .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert!(refused.body["error"].as_str().unwrap().contains("telex"));

    let reply = rig
        .call(
            "POST",
            "/api/people",
            Some(&admin),
            Some(json!({"name": "otto", "role": "operator", "password": OTHER})),
        )
        .await;
    assert_eq!(reply.status, StatusCode::CREATED);
    let otto = rig.login("otto", OTHER).await;
    let changed = rig
        .call(
            "POST",
            "/api/password",
            Some(&otto),
            Some(json!({"current": OTHER, "new": "quiet harbor lantern moss"})),
        )
        .await;
    assert_eq!(changed.status, StatusCode::NO_CONTENT);
    let seen = rig.call("GET", "/api/bridges", Some(&otto), None).await;
    assert_eq!(seen.body["bridges"].as_array().unwrap().len(), 1);
    for (path, body) in [
        ("/api/bridges/broker", Some(mqtt(json!("p")))),
        ("/api/bridges/broker/remove", None),
        ("/api/bridge-check", Some(mqtt(json!("p")))),
        ("/api/bridge-browse", Some(mqtt(json!("p")))),
    ] {
        let refused = rig.call("POST", path, Some(&otto), body).await;
        assert_eq!(refused.status, StatusCode::FORBIDDEN, "{path}");
    }
    let devices = rig
        .call("GET", "/api/bridge-devices", Some(&otto), None)
        .await;
    assert_eq!(devices.status, StatusCode::FORBIDDEN);
    let restarted = rig
        .call("POST", "/api/bridges/broker/restart", Some(&otto), None)
        .await;
    assert_eq!(restarted.status, StatusCode::OK);
    assert_eq!(*host.restarted.lock().unwrap(), ["broker"]);

    let removed = rig
        .call("POST", "/api/bridges/broker/remove", Some(&admin), None)
        .await;
    assert_eq!(removed.status, StatusCode::OK);
    let gone = rig
        .call("POST", "/api/bridges/broker/remove", Some(&admin), None)
        .await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);

    let audit = rig.call("GET", "/api/audit", Some(&admin), None).await;
    let text = audit.body.to_string();
    for action in [
        "add-bridge",
        "change-bridge",
        "restart-bridge",
        "remove-bridge",
    ] {
        assert!(text.contains(action), "{action} is audited: {text}");
    }
    assert!(!text.contains("hunter2"), "no secret in the audit log");
}

/// A host whose bridge `desk` runs, listening on `at`.
struct Running {
    at: String,
}

impl HostBridges for Running {
    fn file(&self) -> Option<String> {
        None
    }

    fn list(&self) -> Vec<BridgeView> {
        let desk: HostedBridge =
            serde_json::from_value(json!({"id": "desk", "protocol": "osc", "addr": self.at}))
                .unwrap();
        let status = clasp_bridge_host::BridgeStatus {
            id: "desk".into(),
            phase: clasp_bridge_host::Phase::Running { since: 0 },
            restarts: 0,
            namespace: Some("/osc".into()),
            link: None,
            last_error: None,
            counts: Default::default(),
            reach: desk.reach(),
        };
        vec![BridgeView {
            settings: desk,
            status: Some(status),
        }]
    }

    fn save(&self, _: HostedBridge) -> Result<(), String> {
        Err("not here".into())
    }

    fn remove(&self, _: &str) -> Result<bool, String> {
        Ok(false)
    }

    fn restart(&self, _: &str) -> bool {
        false
    }
}

#[tokio::test]
async fn a_check_says_who_holds_the_port() {
    let rig = rig("bridges-taken");
    // `desk` holds this one; another program holds the second.
    let desks = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let program = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let free = std::net::UdpSocket::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    let at = desks.local_addr().unwrap().to_string();
    rig.console
        .use_bridges(Arc::new(Running { at: at.clone() }));
    let admin = rig.admin().await;
    let check = |id: &str, addr: String| {
        let body = json!({"bridge": {"id": id, "protocol": "osc", "addr": addr}});
        let rig = &rig;
        let admin = admin.clone();
        async move {
            let reply = rig
                .call("POST", "/api/bridge-check", Some(&admin), Some(body))
                .await;
            assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
            reply.body
        }
    };

    // Its own port, while it runs on it.
    let own = check("desk", at.clone()).await;
    assert_eq!(own["listens"], format!("udp {at}"));
    assert!(own.get("taken").is_none(), "{own}");
    // Another bridge's.
    let theirs = check("lights", at.clone()).await;
    assert!(
        theirs["taken"].as_str().unwrap().contains("bridge desk"),
        "{theirs}"
    );
    // Another program's.
    let other = check("lights", program.local_addr().unwrap().to_string()).await;
    assert!(
        other["taken"].as_str().unwrap().contains("another program"),
        "{other}"
    );
    // Free.
    let open = check("lights", free.to_string()).await;
    assert!(open.get("taken").is_none(), "{open}");
}

/// A host whose device answers a look with what it was asked.
struct Looking;

impl HostBridges for Looking {
    fn file(&self) -> Option<String> {
        None
    }
    fn list(&self) -> Vec<BridgeView> {
        Vec::new()
    }
    fn save(&self, _: HostedBridge) -> Result<(), String> {
        Ok(())
    }
    fn remove(&self, _: &str) -> Result<bool, String> {
        Ok(false)
    }
    fn restart(&self, _: &str) -> bool {
        false
    }
    fn browse(
        &self,
        bridge: &HostedBridge,
        at: Option<String>,
    ) -> crate::history_host::Answer<Json> {
        let addr = bridge.addr.clone();
        Box::pin(async move { Ok(json!({"at": at, "addr": addr, "found": [], "more": false})) })
    }
}

#[tokio::test]
async fn an_admin_looks_through_a_device() {
    let rig = rig("bridges-browse");
    let body = json!({
        "bridge": {"id": "line", "protocol": "opcua", "addr": "10.0.0.7"},
        "at": "nsu=urn:plant;s=Line1",
    });
    // Without a host there is nothing to look through.
    let admin = rig.admin().await;
    let none = rig
        .call(
            "POST",
            "/api/bridge-browse",
            Some(&admin),
            Some(body.clone()),
        )
        .await;
    assert_eq!(none.status, StatusCode::NOT_FOUND);

    rig.console.use_bridges(Arc::new(Looking));
    let looked = rig
        .call("POST", "/api/bridge-browse", Some(&admin), Some(body))
        .await;
    assert_eq!(looked.status, StatusCode::OK, "{}", looked.body);
    assert_eq!(looked.body["at"], "nsu=urn:plant;s=Line1");
    assert_eq!(looked.body["addr"], "10.0.0.7");

    // The default host refuses a protocol whose device says nothing.
    rig.console.use_bridges(Arc::new(Kept::default()));
    let osc = json!({"bridge": {"id": "desk", "protocol": "osc"}});
    let said = rig
        .call("POST", "/api/bridge-browse", Some(&admin), Some(osc))
        .await;
    assert_eq!(said.status, StatusCode::BAD_REQUEST);
    assert!(
        said.body.to_string().contains("cannot look through"),
        "{}",
        said.body
    );
}
