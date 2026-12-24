//! A BUNDLE with a timestamp applies at that time (server time in
//! microseconds), not when it arrives.

use super::peer_harness::{authenticated_router, eventually, last_error, Peer, TOKEN_A};
use super::*;
use clasp_core::{BundleMessage, SetMessage, Value};

fn set(address: &str, value: i64) -> Message {
    Message::Set(SetMessage {
        address: address.to_string(),
        value: Value::Int(value),
        revision: None,
        lock: false,
        unlock: false,
        ttl: None,
    })
}

fn bundle_at(timestamp: Option<u64>, messages: Vec<Message>) -> Message {
    Message::Bundle(BundleMessage {
        timestamp,
        messages,
    })
}

fn in_ms(ms: u64) -> u64 {
    clasp_core::time::now() + ms * 1000
}

#[tokio::test]
async fn a_bundle_applies_at_its_timestamp() {
    let router = Router::new(RouterConfig::default());
    let peer = Peer::connect(&router).await;
    peer.send(bundle_at(Some(in_ms(400)), vec![set("/later", 1)]))
        .await;
    peer.send(set("/now", 1)).await;

    assert!(eventually(|| router.state().get("/now").is_some()).await);
    assert_eq!(
        router.state().get("/later"),
        None,
        "applied before its time"
    );
    assert!(
        eventually(|| router.state().get("/later") == Some(Value::Int(1))).await,
        "never applied"
    );
}

#[tokio::test]
async fn a_bundle_whose_time_has_passed_applies_at_once() {
    let router = Router::new(RouterConfig::default());
    let peer = Peer::connect(&router).await;
    let past = clasp_core::time::now() - 1_000_000;
    peer.send(bundle_at(Some(past), vec![set("/past", 1)]))
        .await;
    assert!(eventually(|| router.state().get("/past").is_some()).await);
}

#[tokio::test]
async fn a_bundle_too_far_ahead_is_refused() {
    let router = Router::new(RouterConfig::default());
    let peer = Peer::connect(&router).await;
    let two_hours = 2 * 3600 * 1000;
    peer.send(bundle_at(Some(in_ms(two_hours)), vec![set("/far", 1)]))
        .await;
    assert!(eventually(|| last_error(&peer) == Some(101)).await);
}

#[tokio::test]
async fn a_bundle_the_token_cannot_write_is_refused_when_it_arrives() {
    let router = authenticated_router(&[(TOKEN_A, "write:/mine/**", None)]);
    let peer = Peer::connect_with_token(&router, Some(TOKEN_A.to_string())).await;
    peer.send(bundle_at(
        Some(in_ms(5_000)),
        vec![set("/mine/a", 1), set("/theirs/a", 1)],
    ))
    .await;
    // As for a bundle applied at once: 403 refuses the whole bundle.
    assert!(eventually(|| last_error(&peer) == Some(403)).await);
}

#[tokio::test]
async fn a_session_may_hold_a_limited_number_of_scheduled_bundles() {
    let router = Router::new(RouterConfig {
        rate_limiting_enabled: false,
        ..RouterConfig::default()
    });
    let peer = Peer::connect(&router).await;
    let at = in_ms(60_000);
    for i in 0..crate::scheduled::MAX_PENDING as i64 {
        peer.send(bundle_at(Some(at), vec![set("/many", i)])).await;
    }
    peer.send(set("/marker", 1)).await;
    assert!(eventually(|| router.state().get("/marker").is_some()).await);
    assert_eq!(last_error(&peer), None);
    assert_eq!(router.state().get("/many"), None);

    peer.send(bundle_at(Some(at), vec![set("/many", -1)])).await;
    assert!(eventually(|| last_error(&peer) == Some(429)).await);
    assert!(last_message(&peer).contains("scheduled"));
}

fn last_message(peer: &Peer) -> String {
    peer.sent
        .lock()
        .iter()
        .rev()
        .find_map(|m| match m {
            Message::Error(e) => Some(e.message.clone()),
            _ => None,
        })
        .unwrap_or_default()
}

#[tokio::test]
async fn a_closed_sessions_scheduled_bundles_are_dropped() {
    let router = Router::new(RouterConfig::default());
    let peer = Peer::connect(&router).await;
    peer.send(bundle_at(Some(in_ms(300)), vec![set("/orphan", 1)]))
        .await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    drop(peer);
    assert!(eventually(|| router.session_count() == 0).await);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(router.state().get("/orphan"), None);
}
