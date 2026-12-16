//! A message over the address limits (`clasp_core::limits`) is refused
//! with an ERROR, and the session carries on.

use super::egress_harness::*;
use super::*;
use clasp_core::error::ErrorCode;
use clasp_core::limits::MAX_ADDRESS_BYTES;
use clasp_core::{GetMessage, SetMessage, Value};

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

async fn wait_for(peer: &OraclePeer, what: &str, found: impl Fn(&Message) -> bool) {
    let start = std::time::Instant::now();
    while start.elapsed() < Duration::from_secs(2) {
        if peer.sent.lock().iter().any(&found) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("never sent {what}; sent {:?}", peer.sent.lock());
}

#[tokio::test]
async fn an_address_over_the_limit_gets_an_error_and_the_session_goes_on() {
    let router = oracle_router(RouterConfig::default());
    let violations: Violations = Default::default();
    let alice = OraclePeer::connect(&router, GRANTS[0].token, vec![], &violations).await;

    let long = format!("/{}", "x".repeat(MAX_ADDRESS_BYTES));
    alice.send(set(&long, 1)).await;
    wait_for(&alice, "an ERROR for the long address", |m| {
        matches!(m, Message::Error(e)
            if e.code == ErrorCode::InvalidAddress as u16 && e.message.contains("bytes"))
    })
    .await;
    assert!(
        router.state.get(&long).is_none(),
        "the long address was stored"
    );

    // The same session still works.
    alice.send(set("/pub/after", 7)).await;
    alice
        .send(Message::Get(GetMessage {
            address: "/pub/after".to_string(),
            correlation_id: None,
        }))
        .await;
    wait_for(&alice, "the value written after the refusal", |m| {
        matches!(m, Message::Snapshot(s)
            if s.params.iter().any(|p| p.address == "/pub/after" && p.value == Value::Int(7)))
    })
    .await;
    router.stop();
    assert_clean(&violations);
}
