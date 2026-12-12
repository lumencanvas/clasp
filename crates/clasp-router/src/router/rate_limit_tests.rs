//! The per-session rate limit: a BUNDLE costs the messages it carries, a
//! flood is answered with one ERROR 429, and the bucket refills.

use super::egress_harness::*;
use super::*;
use clasp_core::{BundleMessage, SetMessage, Value};

fn set(address: &str) -> Message {
    Message::Set(SetMessage {
        address: address.to_string(),
        value: Value::Int(1),
        revision: None,
        lock: false,
        unlock: false,
        ttl: None,
    })
}

fn limited_router() -> Router {
    oracle_router(RouterConfig {
        max_messages_per_second: 10,
        rate_limit_burst: 10,
        rate_limiting_enabled: true,
        ..RouterConfig::default()
    })
}

fn errors_429(peer: &OraclePeer) -> usize {
    peer.sent
        .lock()
        .iter()
        .filter(|m| matches!(m, Message::Error(e) if e.code == 429))
        .count()
}

async fn settle() {
    tokio::time::sleep(Duration::from_millis(100)).await;
}

#[tokio::test]
async fn a_bundle_costs_the_messages_it_carries() {
    let router = limited_router();
    let violations: Violations = Default::default();
    let alice = OraclePeer::connect(&router, GRANTS[0].token, vec![], &violations).await;

    // 15 of a burst of 10 pass together, and leave the bucket in debt.
    let bundle = |tag: &str, n: usize| {
        Message::Bundle(BundleMessage {
            timestamp: None,
            messages: (0..n).map(|i| set(&format!("/pub/{tag}{i}"))).collect(),
        })
    };
    alice.send(bundle("a", 15)).await;
    settle().await;
    assert!(router.state.get("/pub/a14").is_some());
    // At 10 a second the bucket is still about 4 tokens in debt, so a
    // bundle of 2 is refused whole.
    alice.send(bundle("b", 2)).await;
    settle().await;
    assert!(
        router.state.get("/pub/b0").is_none(),
        "the bundle's 15 messages were counted as one"
    );
    assert_eq!(errors_429(&alice), 1);
    router.stop();
}

#[tokio::test]
async fn a_flood_gets_one_error_and_the_bucket_refills() {
    let router = limited_router();
    let violations: Violations = Default::default();
    let alice = OraclePeer::connect(&router, GRANTS[0].token, vec![], &violations).await;

    for i in 0..60 {
        alice.send(set(&format!("/pub/f{i}"))).await;
    }
    settle().await;
    let stored = (0..60)
        .filter(|i| router.state.get(&format!("/pub/f{i}")).is_some())
        .count();
    assert!((10..=13).contains(&stored), "{stored} of 60 were applied");
    assert_eq!(
        errors_429(&alice),
        1,
        "a flood must get one ERROR, not one per frame"
    );

    tokio::time::sleep(Duration::from_millis(300)).await;
    alice.send(set("/pub/after")).await;
    settle().await;
    assert!(
        router.state.get("/pub/after").is_some(),
        "the bucket never refilled"
    );
    router.stop();
}
