//! Egress tests for the delivery paths the randomized test does not reach:
//! the cross-pod bus, the direct-delivery mailbox, rule actions, logged
//! catch-up, MQTT retained values and federation sync. Each writes values
//! of every visibility, then checks that the oracle found nothing and that
//! what the peer may see did arrive.

use super::egress_harness::*;
use super::*;
use clasp_core::{PublishMessage, SetMessage, SubscribeMessage, Value};

const ALICE: usize = 0;
#[cfg(feature = "mqtt-server")]
const BOB: usize = 1;

/// One address of each kind in [`TestPolicy`], and whether Alice (who
/// reads everything and is a member of no room) may see it.
const MIXED: [(&str, bool); 6] = [
    ("/pub/a", true),
    ("/hidden/x", false),
    ("/own/bob/note", false),
    ("/own/alice/note", true),
    ("/room/r1/msg", false),
    ("/redact/meta", true),
];

fn secret_map() -> Value {
    let mut map = std::collections::HashMap::new();
    map.insert("name".to_string(), Value::String("n".into()));
    map.insert("secret".to_string(), Value::String("s".into()));
    Value::Map(map)
}

fn set_msg(address: &str) -> Message {
    Message::Set(SetMessage {
        address: address.to_string(),
        value: secret_map(),
        revision: None,
        lock: false,
        unlock: false,
        ttl: None,
    })
}

fn event(address: &str) -> Message {
    Message::Publish(PublishMessage {
        address: address.to_string(),
        signal: Some(SignalType::Event),
        value: None,
        payload: Some(secret_map()),
        samples: None,
        rate: None,
        id: None,
        phase: None,
        timestamp: None,
        timeline: None,
    })
}

fn subscribe(id: u32, pattern: &str, resume: Option<u64>) -> Message {
    Message::Subscribe(SubscribeMessage {
        id,
        pattern: pattern.to_string(),
        types: vec![],
        options: resume.map(|resume| clasp_core::SubscribeOptions {
            resume: Some(resume),
            ..Default::default()
        }),
    })
}

/// Addresses of the SET, PUBLISH, LOGGED and SNAPSHOT items the peer got.
fn addresses(peer: &OraclePeer) -> Vec<String> {
    let mut out = Vec::new();
    for message in peer.sent.lock().iter() {
        match message {
            Message::Set(s) => out.push(s.address.clone()),
            Message::Publish(p) => out.push(p.address.clone()),
            Message::Logged(l) => out.push(l.publish.address.clone()),
            Message::Snapshot(s) => out.extend(s.params.iter().map(|p| p.address.clone())),
            _ => {}
        }
    }
    out
}

async fn settle() {
    tokio::time::sleep(Duration::from_millis(100)).await;
}

/// The peer got every address in [`MIXED`] it may see, and the oracle
/// found nothing.
fn assert_alice_view(peer: &OraclePeer, violations: &Violations, how: &str) {
    assert_clean(violations);
    let got = addresses(peer);
    for (address, visible) in MIXED {
        assert_eq!(
            got.iter().any(|a| a == address),
            visible,
            "{how}: {address} (visible: {visible}); got {got:?}"
        );
    }
}

fn bus_signal(message: &Message) -> clasp_bus::InboundSignal {
    clasp_bus::InboundSignal {
        subject: "clasp.test".to_string(),
        origin: "pod-remote".to_string(),
        payload: codec::encode(message).unwrap().to_vec(),
    }
}

#[tokio::test]
async fn bus_sets_and_events_reach_only_who_may_see_them() {
    let router = oracle_router(RouterConfig::default());
    let violations = Violations::default();
    let alice = OraclePeer::connect(&router, GRANTS[ALICE].token, vec![], &violations).await;
    alice.send(subscribe(1, "/**", None)).await;
    settle().await;

    let deliverer = router.deliverer();
    for (address, _) in MIXED {
        // A remote SET carries the revision its pod minted.
        let mut set = set_msg(address);
        if let Message::Set(ref mut s) = set {
            s.revision = Some(1);
        }
        deliverer.deliver_inbound(&bus_signal(&set));
    }
    settle().await;
    assert_alice_view(&alice, &violations, "bus SET");

    alice.sent.lock().clear();
    for (address, _) in MIXED {
        deliverer.deliver_inbound(&bus_signal(&event(address)));
    }
    settle().await;
    assert_alice_view(&alice, &violations, "bus PUBLISH");
}

#[tokio::test]
async fn a_direct_frame_reaches_its_target_only_if_it_may_see_it() {
    let router = oracle_router(RouterConfig::default());
    let violations = Violations::default();
    let alice = OraclePeer::connect(&router, GRANTS[ALICE].token, vec![], &violations).await;
    let presence = crate::presence::SessionPresence::new(
        Arc::new(clasp_presence::InMemoryPresence::new(Duration::from_secs(
            30,
        ))),
        "pod-a",
    );
    let deliverer = router.deliverer();
    for (address, _) in MIXED {
        let envelope = clasp_bus::DeliveryEnvelope {
            target_session: alice.session_id.clone(),
            frame: codec::encode(&event(address)).unwrap(),
        };
        deliverer.deliver_direct(
            &clasp_bus::InboundSignal {
                subject: presence.mailbox_subject().to_string(),
                origin: "pod-b".to_string(),
                payload: envelope.encode().to_vec(),
            },
            &presence,
        );
    }
    settle().await;
    assert_alice_view(&alice, &violations, "direct delivery");
}

#[cfg(feature = "rules")]
#[tokio::test]
async fn rule_actions_reach_only_who_may_see_them() {
    let router = oracle_router(RouterConfig::default());
    let violations = Violations::default();
    let alice = OraclePeer::connect(&router, GRANTS[ALICE].token, vec![], &violations).await;
    alice.send(subscribe(1, "/**", None)).await;
    settle().await;

    let actions = MIXED
        .iter()
        .map(|(address, _)| clasp_rules::PendingAction {
            rule_id: "r".to_string(),
            action: clasp_rules::RuleAction::Set {
                address: address.to_string(),
                value: secret_map(),
            },
            origin: "rule".to_string(),
        })
        .collect();
    router.deliverer().execute_rule_actions(actions);
    settle().await;
    assert_alice_view(&alice, &violations, "rule SET");
}

#[tokio::test]
async fn a_logged_catch_up_replays_only_what_the_peer_may_see() {
    let router = oracle_router(RouterConfig::default()).with_event_log(Arc::new(
        crate::event_log::EventLog::new(crate::event_log::ReplayConfig {
            patterns: vec!["/**".to_string()],
            ..Default::default()
        })
        .unwrap(),
    ));
    let violations = Violations::default();
    let writer = OraclePeer::connect(&router, GRANTS[ALICE].token, vec![], &violations).await;
    for (address, _) in MIXED {
        writer.send(event(address)).await;
    }
    settle().await;

    let alice = OraclePeer::connect(
        &router,
        GRANTS[ALICE].token,
        vec!["resume".to_string()],
        &violations,
    )
    .await;
    alice.send(subscribe(1, "/**", Some(0))).await;
    settle().await;
    assert_alice_view(&alice, &violations, "logged catch-up");
}

#[cfg(feature = "mqtt-server")]
#[tokio::test]
async fn mqtt_retained_values_are_what_the_peer_may_see() {
    let router = oracle_router(RouterConfig::default());
    let violations = Violations::default();
    let writer = OraclePeer::connect(&router, GRANTS[ALICE].token, vec![], &violations).await;
    for (address, _) in MIXED {
        writer.send(set_msg(address)).await;
    }
    settle().await;

    let bob = OraclePeer::connect(&router, GRANTS[BOB].token, vec![], &violations).await;
    let session = Arc::clone(router.sessions.get(&bob.session_id).unwrap().value());
    let params = router.state.snapshot("/**").params;
    let retained = router.deliverer().retained_for(&session, params);
    let got: Vec<&str> = retained.iter().map(|p| p.address.as_str()).collect();
    // Bob reads /own/** by scope, and the policy shows him only his own.
    for (address, expected) in [
        ("/pub/a", true),
        ("/hidden/x", false),
        ("/own/bob/note", true),
        ("/own/alice/note", false),
        ("/room/r1/msg", false),
        ("/redact/meta", true),
    ] {
        assert_eq!(got.contains(&address), expected, "{address}: {got:?}");
    }
    let meta = retained
        .iter()
        .find(|p| p.address == "/redact/meta")
        .unwrap();
    assert!(
        matches!(&meta.value, Value::Map(m) if !m.contains_key("secret")),
        "retained /redact/meta not redacted: {:?}",
        meta.value
    );
}

#[cfg(feature = "federation")]
#[tokio::test]
async fn federation_sync_sends_only_what_the_peer_may_see() {
    use clasp_core::{FederationOp, FederationSyncMessage};
    use std::collections::HashMap;

    let router = oracle_router(RouterConfig {
        features: vec!["param".to_string(), "federation".to_string()],
        ..Default::default()
    });
    let violations = Violations::default();
    let writer = OraclePeer::connect(&router, GRANTS[ALICE].token, vec![], &violations).await;
    for (address, _) in MIXED {
        writer.send(set_msg(address)).await;
    }
    settle().await;

    let peer = OraclePeer::connect(
        &router,
        GRANTS[ALICE].token,
        vec!["federation".to_string()],
        &violations,
    )
    .await;
    let sync = |op, revisions| {
        Message::FederationSync(FederationSyncMessage {
            op,
            patterns: vec!["/**".to_string()],
            revisions,
            since_revision: None,
            origin: Some("peer".to_string()),
        })
    };
    peer.send(sync(FederationOp::DeclareNamespaces, HashMap::new()))
        .await;
    peer.send(sync(FederationOp::RequestSync, HashMap::new()))
        .await;
    settle().await;
    assert_alice_view(&peer, &violations, "RequestSync");

    peer.sent.lock().clear();
    let stale: HashMap<String, u64> = MIXED.iter().map(|(a, _)| (a.to_string(), 0)).collect();
    peer.send(sync(FederationOp::RevisionVector, stale)).await;
    settle().await;
    assert_alice_view(&peer, &violations, "RevisionVector");
}
