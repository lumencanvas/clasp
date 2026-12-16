//! A client learns another session's id from nothing it is sent: a value's
//! `writer` is shown only to the session that wrote it, and a write
//! refused by another session's lock does not name that session.

use super::egress_harness::{oracle_router, OraclePeer, Violations};
use super::*;
use clasp_core::{GetMessage, SetMessage, Value};

const ALICE: &str = "cpsk_alicealicealicealicealicealice";
const BOB: &str = "cpsk_bobbobbobbobbobbobbobbobbobbob";

fn set(address: &str, value: i64, lock: bool) -> Message {
    Message::Set(SetMessage {
        address: address.to_string(),
        value: Value::Int(value),
        revision: None,
        lock,
        unlock: false,
        ttl: None,
    })
}

fn get(address: &str) -> Message {
    Message::Get(GetMessage {
        address: address.to_string(),
        correlation_id: None,
    })
}

/// Wait until `peer` has been sent a message `pick` accepts.
async fn wait_for<T>(peer: &OraclePeer, pick: impl Fn(&Message) -> Option<T>) -> T {
    let start = std::time::Instant::now();
    while start.elapsed() < Duration::from_secs(2) {
        if let Some(found) = peer.sent.lock().iter().find_map(&pick) {
            return found;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("never sent: {:?}", peer.sent.lock());
}

fn writer_of(address: &str) -> impl Fn(&Message) -> Option<Option<String>> + '_ {
    move |msg| match msg {
        Message::Snapshot(snapshot) => snapshot
            .params
            .iter()
            .find(|p| p.address == address)
            .map(|p| p.writer.clone()),
        _ => None,
    }
}

async fn alice_and_bob() -> (Router, OraclePeer, OraclePeer) {
    let router = oracle_router(RouterConfig {
        features: vec!["param".to_string()],
        ..Default::default()
    });
    let violations: Violations = Default::default();
    let alice = OraclePeer::connect(&router, ALICE, vec![], &violations).await;
    let bob = OraclePeer::connect(&router, BOB, vec![], &violations).await;
    (router, alice, bob)
}

#[tokio::test]
async fn only_the_writer_sees_itself_as_writer() {
    let (_router, alice, bob) = alice_and_bob().await;
    bob.send(set("/pub/knob", 1, false)).await;
    wait_for(&bob, |m| matches!(m, Message::Ack(_)).then_some(())).await;

    bob.send(get("/pub/knob")).await;
    let seen_by_bob = wait_for(&bob, writer_of("/pub/knob")).await;
    assert_eq!(seen_by_bob.as_deref(), Some(bob.session_id.as_str()));

    alice.send(get("/pub/knob")).await;
    let seen_by_alice = wait_for(&alice, writer_of("/pub/knob")).await;
    assert_eq!(seen_by_alice, None);
}

#[tokio::test]
async fn a_lock_refusal_does_not_name_the_holder() {
    let (_router, alice, bob) = alice_and_bob().await;
    bob.send(set("/pub/fader", 1, true)).await;
    wait_for(&bob, |m| matches!(m, Message::Ack(_)).then_some(())).await;

    alice.send(set("/pub/fader", 2, false)).await;
    let error = wait_for(&alice, |m| match m {
        Message::Error(e) => Some(e.clone()),
        _ => None,
    })
    .await;
    assert_eq!(error.code, 401, "{error:?}");
    assert!(!error.message.contains(&bob.session_id), "{error:?}");
}
