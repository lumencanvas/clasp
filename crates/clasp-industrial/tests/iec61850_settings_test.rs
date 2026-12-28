//! Settings in setting groups: a write goes into the group in force (or
//! the one `setting_group` names) by the edit sequence, and the group in
//! force is switched by writing the setting group control block.

#![cfg(feature = "iec61850")]

use clasp_bridge::{Bridge, BridgeSpec};
use clasp_core::{Message, SetMessage, Value};
use iec61850_kit::proto::mms::association::AssociationConfig;
use iec61850_kit::server::{Ied, Server, ServerConfig};
use serde_json::json;

#[path = "iec61850_support/seen.rs"]
mod seen;
use seen::Seen;

const BAY: &str = include_str!("../examples/iec61850_bay.icd");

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

async fn bridge(addr: &str, group: Option<u32>) -> (Box<dyn Bridge>, Seen) {
    bridge_with(addr, group, None).await
}

async fn bridge_with(
    addr: &str,
    group: Option<u32>,
    password: Option<&str>,
) -> (Box<dyn Bridge>, Seen) {
    let mut options = json!({
        "namespace": "/bay",
        "writes": true,
        "interval_ms": 200,
        "points": [
            {"name": "multiplier", "source": "BAY1LD0/PTOC1.TmMult.setMag.f[SG]", "access": "readwrite"},
            {"name": "group", "source": "BAY1LD0/LLN0.SGCB.ActSG[SP]", "access": "readwrite"},
        ],
    });
    if let Some(group) = group {
        options["setting_group"] = json!(group);
    }
    if let Some(password) = password {
        options["password"] = json!(password);
    }
    let mut bridge = clasp_industrial::create_bridge(BridgeSpec {
        id: "bay".into(),
        protocol: "iec61850".into(),
        addr: addr.into(),
        options: Some(options),
        ..Default::default()
    })
    .unwrap();
    let seen = Seen::new(bridge.start().await.unwrap());
    (bridge, seen)
}

#[tokio::test]
async fn a_setting_is_edited_in_its_group_and_a_group_is_put_in_force() {
    let server = Server::bind("127.0.0.1:0", Ied::from_scl(BAY, Some("BAY1")).unwrap()).unwrap();
    let addr = server.local_addr().unwrap().to_string();
    std::thread::spawn(move || {
        let _ = server.run();
    });

    let (mut b, mut seen) = bridge(&addr, None).await;
    let at = |s: &Seen, a: &str| s.at(a).cloned();
    assert!(
        seen.until(|s| at(s, "/bay/multiplier") == Some(Value::Float(1.0))
            && at(s, "/bay/group") == Some(Value::Int(1)))
            .await,
        "{:?} {:?}",
        seen.values,
        seen.errors
    );
    // Into the group in force.
    b.send(set("/bay/multiplier", Value::Float(1.5)))
        .await
        .unwrap();
    assert!(
        seen.until(|s| at(s, "/bay/multiplier") == Some(Value::Float(1.5)))
            .await,
        "{:?} {:?}",
        seen.values,
        seen.errors
    );
    // Group 2 in force, with its own multiplier.
    b.send(set("/bay/group", Value::Int(2))).await.unwrap();
    assert!(
        seen.until(|s| at(s, "/bay/group") == Some(Value::Int(2))
            && at(s, "/bay/multiplier") == Some(Value::Float(2.0)))
            .await,
        "{:?} {:?}",
        seen.values,
        seen.errors
    );
    b.stop().await.unwrap();

    // Group 1 edited while group 2 is in force: nothing changes until it
    // is put in force again.
    let (mut b, mut seen) = bridge(&addr, Some(1)).await;
    assert!(
        seen.until(|s| at(s, "/bay/group") == Some(Value::Int(2)))
            .await
    );
    b.send(set("/bay/multiplier", Value::Float(3.0)))
        .await
        .unwrap();
    assert!(
        seen.until(|s| s.status("writes") == Some(Value::Int(1)))
            .await,
        "{:?} {:?}",
        seen.values,
        seen.errors
    );
    // The value goes back to what is in force.
    assert!(
        seen.until(|s| at(s, "/bay/multiplier") == Some(Value::Float(2.0)))
            .await
    );
    b.send(set("/bay/group", Value::Int(1))).await.unwrap();
    assert!(
        seen.until(|s| at(s, "/bay/group") == Some(Value::Int(1))
            && at(s, "/bay/multiplier") == Some(Value::Float(3.0)))
            .await,
        "{:?} {:?}",
        seen.values,
        seen.errors
    );
    b.stop().await.unwrap();
}

#[tokio::test]
async fn an_ied_with_an_acse_password_takes_only_who_gives_it() {
    let config = ServerConfig {
        association: AssociationConfig {
            password: Some("bay one".into()),
            ..Default::default()
        },
        ..Default::default()
    };
    let ied = Ied::from_scl(BAY, Some("BAY1")).unwrap();
    let server = Server::bind_with("127.0.0.1:0", ied, &config).unwrap();
    let addr = server.local_addr().unwrap().to_string();
    std::thread::spawn(move || {
        let _ = server.run();
    });

    let (mut b, mut seen) = bridge_with(&addr, None, Some("wrong")).await;
    // Refused at the association, which `_status` says.
    let refused = |s: &Seen| {
        matches!(s.at("/bay/_status"), Some(Value::Map(m))
            if matches!(m.get("error"), Some(Value::String(e)) if e.contains("association refused")))
    };
    assert!(seen.until(refused).await, "{:?}", seen.values);
    assert!(seen.at("/bay/group").is_none());
    b.stop().await.unwrap();

    let (mut b, mut seen) = bridge_with(&addr, None, Some("bay one")).await;
    assert!(
        seen.until(|s| s.at("/bay/group") == Some(&Value::Int(1)))
            .await,
        "{:?} {:?}",
        seen.values,
        seen.errors
    );
    b.stop().await.unwrap();
}
