//! A federation peer writes only inside the namespaces it declared,
//! whether the write comes on its own or inside a BUNDLE.

use super::egress_harness::*;
use super::*;
use clasp_core::{BundleMessage, FederationOp, FederationSyncMessage, SetMessage, Value};
use std::collections::HashMap;

fn config() -> RouterConfig {
    RouterConfig {
        features: vec!["param".to_string(), "federation".to_string()],
        ..Default::default()
    }
}

fn set(address: &str) -> SetMessage {
    SetMessage {
        address: address.to_string(),
        value: Value::Int(1),
        revision: None,
        lock: false,
        unlock: false,
        ttl: None,
    }
}

fn publish(address: &str) -> clasp_core::PublishMessage {
    clasp_core::PublishMessage {
        address: address.to_string(),
        signal: Some(SignalType::Event),
        value: Some(Value::Int(1)),
        payload: None,
        samples: None,
        rate: None,
        id: None,
        phase: None,
        timestamp: None,
        timeline: None,
    }
}

fn bundle(messages: Vec<Message>) -> Message {
    Message::Bundle(BundleMessage {
        timestamp: None,
        messages,
    })
}

/// Send `msg` and return the first ACK or ERROR the peer gets for it.
async fn answer(peer: &OraclePeer, msg: Message) -> Message {
    peer.sent.lock().clear();
    peer.send(msg).await;
    let start = std::time::Instant::now();
    while start.elapsed() < Duration::from_secs(2) {
        let found = peer
            .sent
            .lock()
            .iter()
            .find(|m| matches!(m, Message::Ack(_) | Message::Error(_)))
            .cloned();
        if let Some(found) = found {
            return found;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("no ACK or ERROR");
}

fn assert_denied(msg: &Message, what: &str) {
    match msg {
        Message::Error(e) => assert_eq!(e.code, 403, "{what}: {e:?}"),
        other => panic!("{what}: expected a 403, got {other:?}"),
    }
}

/// A peer in open mode that declared `/site/**`.
async fn site_peer(router: &Router, violations: &Violations) -> OraclePeer {
    let peer = OraclePeer::connect(router, "", vec!["federation".to_string()], violations).await;
    let declare = Message::FederationSync(FederationSyncMessage {
        op: FederationOp::DeclareNamespaces,
        patterns: vec!["/site/**".to_string()],
        revisions: HashMap::new(),
        since_revision: None,
        origin: Some("peer".to_string()),
    });
    assert!(matches!(answer(&peer, declare).await, Message::Ack(_)));
    peer
}

#[tokio::test]
async fn a_bundled_set_outside_the_declared_namespaces_is_refused() {
    let router = Router::new(config());
    let violations = Violations::default();
    let peer = site_peer(&router, &violations).await;

    assert_denied(
        &answer(&peer, Message::Set(set("/other/x"))).await,
        "SET outside the namespace",
    );
    assert_denied(
        &answer(&peer, bundle(vec![Message::Set(set("/other/y"))])).await,
        "bundled SET outside the namespace",
    );
    assert_denied(
        &answer(
            &peer,
            bundle(vec![
                Message::Set(set("/site/a")),
                Message::Set(set("/other/z")),
            ]),
        )
        .await,
        "bundle with one SET outside the namespace",
    );
    for address in ["/other/x", "/other/y", "/other/z", "/site/a"] {
        assert!(
            router.state().get(address).is_none(),
            "{address} was written"
        );
    }

    assert!(matches!(
        answer(&peer, bundle(vec![Message::Set(set("/site/b"))])).await,
        Message::Ack(_)
    ));
    assert!(router.state().get("/site/b").is_some());
}

#[tokio::test]
async fn a_bundled_publish_outside_the_declared_namespaces_is_refused() {
    let router = Router::new(config());
    let violations = Violations::default();
    let peer = site_peer(&router, &violations).await;

    assert_denied(
        &answer(&peer, Message::Publish(publish("/other/e"))).await,
        "PUBLISH outside the namespace",
    );
    assert_denied(
        &answer(&peer, bundle(vec![Message::Publish(publish("/other/e"))])).await,
        "bundled PUBLISH outside the namespace",
    );
}
