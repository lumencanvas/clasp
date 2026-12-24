//! A GET's reply carries the GET's correlation id back, so a client can
//! tell it from the SNAPSHOTs sent after WELCOME and after a SUBSCRIBE. The
//! router lists `getid` in WELCOME; a GET without an id gets a reply
//! without one, as from a 4.5 router.

use super::egress_harness::{oracle_router, OraclePeer, Violations, GRANTS};
use super::*;
use clasp_core::{GetMessage, SetMessage, Value};

const ALICE: usize = 0;
const BOB: usize = 1;

fn get(address: &str, correlation_id: Option<u32>) -> Message {
    Message::Get(GetMessage {
        address: address.to_string(),
        correlation_id,
    })
}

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

/// The first message `peer` is sent that `pick` accepts.
async fn first<T>(peer: &OraclePeer, pick: impl Fn(&Message) -> Option<T>) -> T {
    let start = std::time::Instant::now();
    while start.elapsed() < Duration::from_secs(2) {
        if let Some(found) = peer.sent.lock().iter().find_map(&pick) {
            return found;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("never sent: {:?}", peer.sent.lock());
}

/// The SNAPSHOT that holds `address`, as (correlation id, value).
fn snapshot_of(address: &str) -> impl Fn(&Message) -> Option<(Option<u32>, Value)> + '_ {
    move |msg| match msg {
        Message::Snapshot(snapshot) => snapshot
            .params
            .iter()
            .find(|p| p.address == address)
            .map(|p| (snapshot.correlation_id, p.value.clone())),
        _ => None,
    }
}

fn error_with(code: u16) -> impl Fn(&Message) -> Option<Option<u32>> {
    move |msg| match msg {
        Message::Error(error) if error.code == code => Some(error.correlation_id),
        _ => None,
    }
}

async fn peer(router: &Router, who: usize, features: &[&str]) -> OraclePeer {
    let violations: Violations = Default::default();
    let features = features.iter().map(|f| f.to_string()).collect();
    OraclePeer::connect(router, GRANTS[who].token, features, &violations).await
}

fn router() -> Router {
    oracle_router(RouterConfig {
        features: vec!["param".to_string()],
        ..Default::default()
    })
}

#[tokio::test]
async fn welcome_lists_getid() {
    let router = router();
    let alice = peer(&router, ALICE, &[]).await;
    let features = first(&alice, |m| match m {
        Message::Welcome(welcome) => Some(welcome.features.clone()),
        _ => None,
    })
    .await;
    assert!(features.iter().any(|f| f == "getid"), "{features:?}");
}

#[tokio::test]
async fn a_get_hit_carries_its_id_back() {
    let router = router();
    let alice = peer(&router, ALICE, &[]).await;
    alice.send(set("/pub/knob", 7)).await;
    alice.send(get("/pub/knob", Some(41))).await;
    let (id, value) = first(&alice, snapshot_of("/pub/knob")).await;
    assert_eq!(id, Some(41));
    assert_eq!(value, Value::Int(7));
}

#[tokio::test]
async fn a_get_without_an_id_gets_a_reply_without_one() {
    let router = router();
    let alice = peer(&router, ALICE, &[]).await;
    alice.send(set("/pub/knob", 7)).await;
    alice.send(get("/pub/knob", None)).await;
    let (id, _) = first(&alice, snapshot_of("/pub/knob")).await;
    assert_eq!(id, None);
}

#[tokio::test]
async fn a_get_miss_carries_its_id_back() {
    let router = router();
    let alice = peer(&router, ALICE, &["notfound"]).await;
    alice.send(get("/pub/nothing", Some(42))).await;
    assert_eq!(first(&alice, error_with(201)).await, Some(42));
}

#[tokio::test]
async fn a_refused_get_carries_its_id_back() {
    let router = router();
    // Bob may read /pub/**, /own/**, /room/**, /redact/** and /clasp/**.
    let bob = peer(&router, BOB, &[]).await;
    bob.send(get("/secret/x", Some(43))).await;
    assert_eq!(first(&bob, error_with(301)).await, Some(43));
}

/// The snapshot a SUBSCRIBE gets is not a GET reply, even when a GET of the
/// same address waits.
#[tokio::test]
async fn a_subscription_snapshot_carries_no_id() {
    let router = router();
    let alice = peer(&router, ALICE, &[]).await;
    alice.send(set("/pub/knob", 7)).await;
    alice
        .send(Message::Subscribe(clasp_core::SubscribeMessage {
            id: 9,
            pattern: "/pub/**".to_string(),
            types: vec![],
            options: None,
        }))
        .await;
    let (id, _) = first(&alice, snapshot_of("/pub/knob")).await;
    assert_eq!(id, None);
}
