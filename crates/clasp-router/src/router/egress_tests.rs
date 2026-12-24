//! Randomized egress test: clients with different scopes write, subscribe,
//! read and signal at random under a policy with every kind of rule, and
//! the oracle checks every frame each of them is sent.

use super::egress_harness::*;
use super::*;
use clasp_core::{
    AnnounceMessage, BundleMessage, GesturePhase, GetMessage, PublishMessage, QueryMessage,
    SetMessage, SignalDefinition, SubscribeMessage, UnsubscribeMessage, Value,
};

const ADDRESSES: [&str; 10] = [
    "/pub/a",
    "/pub/b/c",
    "/hidden/x",
    "/hidden/y/z",
    "/own/alice/note",
    "/own/bob/note",
    "/room/r1/msg",
    "/room/r2/msg",
    "/redact/meta",
    "/redact/deep/meta",
];

/// The membership values `/room/r1/**` visibility reads. They change only
/// at quiet points of a run (see [`change_membership`]).
const MEMBERS: [&str; 3] = [
    "/room/r1/members/alice",
    "/room/r1/members/bob",
    "/room/r1/members/dave",
];

/// Steps between membership changes.
const MEMBERSHIP_EVERY: u64 = 100;

const PATTERNS: [&str; 15] = [
    "/**",
    "/pub/**",
    "/hidden/**",
    "/own/**",
    "/own/bob/**",
    "/room/**",
    "/room/r1/**",
    "/room/*/msg",
    "/redact/**",
    "/*/meta",
    "/clasp/**",
    // Nested and leading `**`, as the matcher must handle them.
    "/**/meta",
    "/**/**/msg",
    "/room/**/**",
    "/**/own/**/note",
];

fn value(rng: &mut Rng, n: u64) -> Value {
    match rng.below(4) {
        0 => Value::Int(n as i64),
        1 => Value::Null,
        _ => {
            let mut map = std::collections::HashMap::new();
            map.insert("name".to_string(), Value::String(format!("v{n}")));
            map.insert("secret".to_string(), Value::String(format!("s{n}")));
            Value::Map(map)
        }
    }
}

fn publish(
    address: &str,
    signal: SignalType,
    value: Option<Value>,
    payload: Option<Value>,
) -> PublishMessage {
    PublishMessage {
        address: address.to_string(),
        signal: Some(signal),
        value,
        payload,
        samples: None,
        rate: None,
        id: None,
        phase: None,
        timestamp: None,
        timeline: None,
    }
}

fn set(address: &str, value: Value) -> SetMessage {
    SetMessage {
        address: address.to_string(),
        value,
        revision: None,
        lock: false,
        unlock: false,
        ttl: None,
    }
}

/// One random step by one peer.
fn step(rng: &mut Rng, n: u64, peers: &[OraclePeer]) -> Message {
    let address = rng.pick(&ADDRESSES).to_string();
    match rng.below(12) {
        0 | 1 => Message::Subscribe(SubscribeMessage {
            id: rng.below(6) as u32,
            pattern: rng.pick(&PATTERNS).to_string(),
            types: vec![],
            options: None,
        }),
        2 => Message::Unsubscribe(UnsubscribeMessage {
            id: rng.below(6) as u32,
        }),
        3 | 4 => Message::Set(set(&address, value(rng, n))),
        5 => {
            let signal = *rng.pick(&[SignalType::Event, SignalType::Stream]);
            let v = value(rng, n);
            if rng.below(2) == 0 {
                Message::Publish(publish(&address, signal, Some(v), None))
            } else {
                Message::Publish(publish(&address, signal, None, Some(v)))
            }
        }
        6 => {
            let other = rng.pick(&ADDRESSES).to_string();
            Message::Bundle(BundleMessage {
                timestamp: None,
                messages: vec![
                    Message::Set(set(&address, value(rng, n))),
                    Message::Publish(publish(
                        &other,
                        SignalType::Event,
                        Some(value(rng, n)),
                        None,
                    )),
                ],
            })
        }
        7 => Message::Get(GetMessage {
            address,
            correlation_id: None,
        }),
        8 => Message::Announce(AnnounceMessage {
            namespace: "/".to_string(),
            signals: vec![SignalDefinition {
                address,
                signal_type: SignalType::Param,
                datatype: None,
                access: None,
                meta: None,
            }],
            meta: None,
        }),
        9 => Message::Query(QueryMessage {
            pattern: rng.pick(&PATTERNS).to_string(),
        }),
        10 => {
            let target = &rng.pick(peers).session_id;
            Message::Publish(publish(
                &format!("{}{}", clasp_core::P2P_SIGNAL_PREFIX, target),
                SignalType::Event,
                Some(value(rng, n)),
                None,
            ))
        }
        _ => {
            let mut gesture = publish(&address, SignalType::Gesture, Some(value(rng, n)), None);
            gesture.id = Some(rng.below(3) as u32);
            gesture.phase = Some(*rng.pick(&[
                GesturePhase::Start,
                GesturePhase::Move,
                GesturePhase::Move,
                GesturePhase::End,
            ]));
            Message::Publish(gesture)
        }
    }
}

/// Join or leave the room while nothing is in flight.
///
/// Visibility in `/room/r1` depends on membership, so a frame admitted
/// just before a membership change and checked by the harness just after
/// it would look like a leak. Traffic stops, settles, the membership
/// changes, and the change lands before traffic resumes, so the router and
/// both oracles see one state.
async fn change_membership(rng: &mut Rng, router: &Router, writer: &OraclePeer) {
    tokio::time::sleep(Duration::from_millis(40)).await;
    let address = *rng.pick(&MEMBERS);
    let value = if rng.below(2) == 0 {
        Value::Null
    } else {
        Value::Int(1)
    };
    writer.send(Message::Set(set(address, value.clone()))).await;
    let start = std::time::Instant::now();
    while router.state.get(address).as_ref() != Some(&value) {
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "membership change at {address} never landed"
        );
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
}

pub(super) async fn run(seed: u64, steps: u64) {
    let router = oracle_router(RouterConfig::default());
    router.ensure_background_tasks();
    let violations: Violations = Default::default();
    let mut peers = Vec::new();
    for grant in &GRANTS {
        peers.push(OraclePeer::connect(&router, grant.token, vec![], &violations).await);
    }
    let mut rng = Rng::new(seed);
    for n in 0..steps {
        if n % MEMBERSHIP_EVERY == 0 {
            // Alice may write anywhere.
            change_membership(&mut rng, &router, &peers[0]).await;
        }
        let i = rng.below(peers.len());
        let msg = step(&mut rng, n, &peers);
        peers[i].send(msg).await;
        if n % 16 == 0 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }
    // Let queued work, spawned fan-outs and the gesture flush finish.
    tokio::time::sleep(Duration::from_millis(150)).await;
    router.stop();
    assert_clean(&violations);
    // The run exercised delivery, not only refusals.
    let delivered: usize = peers
        .iter()
        .map(|p| {
            p.sent
                .lock()
                .iter()
                .filter(|m| matches!(m, Message::Set(_) | Message::Publish(_)))
                .count()
        })
        .sum();
    assert!(delivered > 0, "seed {seed}: nothing was delivered");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn random_traffic_sends_no_session_what_it_may_not_see() {
    for seed in 1..=12 {
        run(seed, 400).await;
    }
}
