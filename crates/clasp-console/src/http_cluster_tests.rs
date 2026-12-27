//! Cluster and Federation through the real routes.

use std::sync::Arc;

use super::*;
use crate::federation_host::{HostFederation, LeafLink};

struct Leaf;

impl HostFederation for Leaf {
    fn leaf(&self) -> LeafLink {
        LeafLink {
            hub: "ws://hub:7330".into(),
            site_id: "site-a".into(),
            namespaces: vec!["/site-a/**".into()],
            token: true,
            state: "waiting".into(),
            since: 1_000,
            attempts: 2,
            problem: Some("could not connect: refused".into()),
            retry_at: Some(6_000),
            hub_id: None,
            hub_namespaces: Vec::new(),
            synced: Vec::new(),
            received: 0,
            last_received: None,
        }
    }
}

#[tokio::test]
async fn a_relay_on_its_own_has_no_bus_and_no_link() {
    let rig = rig("cluster");
    let admin = rig.admin().await;
    let cluster = rig.call("GET", "/api/cluster", Some(&admin), None).await;
    assert_eq!(cluster.status, StatusCode::OK, "{}", cluster.body);
    assert!(cluster.body["pod_id"]
        .as_str()
        .is_some_and(|p| !p.is_empty()));
    assert!(cluster.body["bus"].is_null());

    let fed = rig.call("GET", "/api/federation", Some(&admin), None).await;
    assert!(fed.body["leaf"].is_null());
    assert_eq!(fed.body["peers"], json!([]));

    rig.console.use_federation(Arc::new(Leaf));
    let fed = rig.call("GET", "/api/federation", Some(&admin), None).await;
    assert_eq!(fed.body["leaf"]["state"], "waiting");
    assert_eq!(fed.body["leaf"]["attempts"], 2);
    assert!(fed.body["leaf"].get("hub_id").is_none());
}
