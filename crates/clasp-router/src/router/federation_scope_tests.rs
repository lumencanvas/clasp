//! Who may act as a federation peer. In authenticated mode the HELLO
//! feature `federation` is a request, not a grant: the token needs a
//! `federation:` scope (or `admin:`), and every namespace the peer declares
//! must fall inside it as well as inside its read scopes. Open mode keeps
//! the feature alone.

use super::egress_harness::*;
use super::*;
use clasp_core::{FederationOp, FederationSyncMessage};
use std::collections::HashMap;

const READER: usize = 0;
const SITE_PEER: usize = 1;
const FED_ONLY: usize = 2;
const ROOT: usize = 3;

const PEER_GRANTS: [Grant; 4] = [
    Grant {
        token: "cpsk_readerreaderreaderreaderreade",
        subject: "reader",
        scopes: "read:/**,write:/**",
    },
    Grant {
        token: "cpsk_sitepeersitepeersitepeersitep",
        subject: "site-peer",
        scopes: "read:/**,write:/site/**,federation:/site/**",
    },
    Grant {
        token: "cpsk_fedonlyfedonlyfedonlyfedonlyf",
        subject: "fed-only",
        scopes: "federation:/**",
    },
    Grant {
        token: "cpsk_rootrootrootrootrootrootrootr",
        subject: "root",
        scopes: "admin:/**",
    },
];

fn config() -> RouterConfig {
    RouterConfig {
        features: vec!["param".to_string(), "federation".to_string()],
        ..Default::default()
    }
}

fn declare(patterns: &[&str]) -> Message {
    Message::FederationSync(FederationSyncMessage {
        op: FederationOp::DeclareNamespaces,
        patterns: patterns.iter().map(|p| p.to_string()).collect(),
        revisions: HashMap::new(),
        since_revision: None,
        origin: Some("peer".to_string()),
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

async fn connect(router: &Router, grant: usize, violations: &Violations) -> OraclePeer {
    OraclePeer::connect(
        router,
        PEER_GRANTS[grant].token,
        vec!["federation".to_string()],
        violations,
    )
    .await
}

fn assert_denied(msg: &Message, what: &str) {
    match msg {
        Message::Error(e) => assert_eq!(e.code, 403, "{what}: {e:?}"),
        other => panic!("{what}: expected a 403, got {other:?}"),
    }
}

#[tokio::test]
async fn hello_feature_alone_does_not_make_a_peer() {
    let router = router_with_grants(config(), &PEER_GRANTS);
    let violations = Violations::default();
    let peer = connect(&router, READER, &violations).await;

    let session = router.sessions.get(&peer.session_id).unwrap().clone();
    assert!(!session.is_federation_peer());
    assert_denied(
        &answer(&peer, declare(&["/site/**"])).await,
        "declare without a federation scope",
    );
    assert!(session.federation_namespaces().is_empty());
    assert_clean(&violations);
}

#[tokio::test]
async fn declared_namespaces_must_fall_inside_the_federation_scope() {
    let router = router_with_grants(config(), &PEER_GRANTS);
    let violations = Violations::default();
    let peer = connect(&router, SITE_PEER, &violations).await;

    assert!(matches!(
        answer(&peer, declare(&["/site/**"])).await,
        Message::Ack(_)
    ));
    assert_denied(
        &answer(&peer, declare(&["/site/**", "/**"])).await,
        "declare outside the federation scope",
    );
    assert_denied(
        &answer(&peer, declare(&["/other/**"])).await,
        "declare outside the federation scope",
    );
    let session = router.sessions.get(&peer.session_id).unwrap().clone();
    assert_eq!(
        session.federation_namespaces(),
        vec!["/site/**".to_string()]
    );
    assert_clean(&violations);
}

#[tokio::test]
async fn a_federation_scope_does_not_grant_read() {
    let router = router_with_grants(config(), &PEER_GRANTS);
    let violations = Violations::default();
    let peer = connect(&router, FED_ONLY, &violations).await;

    assert!(router
        .sessions
        .get(&peer.session_id)
        .unwrap()
        .is_federation_peer());
    assert_denied(
        &answer(&peer, declare(&["/site/**"])).await,
        "declare without read",
    );
    assert_clean(&violations);
}

#[tokio::test]
async fn admin_may_federate_anything() {
    let router = router_with_grants(config(), &PEER_GRANTS);
    let violations = Violations::default();
    let peer = connect(&router, ROOT, &violations).await;

    assert!(matches!(
        answer(&peer, declare(&["/**"])).await,
        Message::Ack(_)
    ));
    assert_clean(&violations);
}

#[tokio::test]
async fn open_mode_keeps_the_hello_feature() {
    let router = Router::new(config());
    let violations = Violations::default();
    let peer = OraclePeer::connect(&router, "", vec!["federation".to_string()], &violations).await;

    assert!(matches!(
        answer(&peer, declare(&["/**"])).await,
        Message::Ack(_)
    ));
}
