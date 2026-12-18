//! The Phase 4 cluster gates, run against two real relay processes joined by
//! a real NATS server and a real Redis presence store.
//!
//! Ignored by default and gated on `TEST_NATS_URL` and `TEST_REDIS_URL`. To run:
//!
//! ```bash
//! docker run --rm -d --name clasp-nats-test -p 4222:4222 nats:2.11-alpine
//! docker run --rm -d --name clasp-redis-test -p 6379:6379 redis:7-alpine
//! TEST_NATS_URL=nats://127.0.0.1:4222 TEST_REDIS_URL=redis://127.0.0.1:6379 \
//!     cargo test --features presence-redis --test cluster_presence_test -- --ignored --nocapture
//! ```

#![cfg(all(unix, feature = "presence-redis"))]

mod common;

use clasp_client::Clasp;
use clasp_core::Value;
use clasp_presence::{PresenceStore, RedisPresence};
use common::RelayProcess;
use std::future::Future;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

/// Presence lifetime given to the relays. Short, so the expiry gate runs in
/// seconds; the heartbeat stays well inside it.
const TTL_SECS: u64 = 3;
const HEARTBEAT_SECS: &str = "1";
const DEADLINE: Duration = Duration::from_secs(10);

struct Env {
    nats: String,
    redis: String,
}

fn env() -> Option<Env> {
    Some(Env {
        nats: std::env::var("TEST_NATS_URL").ok()?,
        redis: std::env::var("TEST_REDIS_URL").ok()?,
    })
}

fn start_pod(env: &Env, name: &str) -> RelayProcess {
    let ttl = TTL_SECS.to_string();
    RelayProcess::start(&[
        "--nats-url",
        &env.nats,
        "--redis-url",
        &env.redis,
        "--presence-ttl",
        &ttl,
        "--presence-heartbeat",
        HEARTBEAT_SECS,
        "--pod-id",
        name,
    ])
}

fn pod_id(relay: &RelayProcess) -> String {
    let log = relay.log_with("Pod id: ");
    log.lines()
        .find_map(|line| line.split("Pod id: ").nth(1))
        .unwrap_or_else(|| panic!("no pod id in log:\n{log}"))
        .trim()
        .to_string()
}

async fn connect(relay: &RelayProcess) -> Clasp {
    Clasp::builder(&relay.url())
        .reconnect(false)
        .connect()
        .await
        .expect("client connects")
}

/// Subscribe and forward every value that arrives to a channel.
async fn collect(client: &Clasp, pattern: &str) -> mpsc::UnboundedReceiver<Value> {
    let (tx, rx) = mpsc::unbounded_channel();
    client
        .subscribe(pattern, move |value, _| {
            let _ = tx.send(value);
        })
        .await
        .expect("subscribe");
    rx
}

async fn eventually<F, Fut>(deadline: Duration, check: F) -> bool
where
    F: Fn() -> Fut,
    Fut: Future<Output = bool>,
{
    let until = Instant::now() + deadline;
    while Instant::now() < until {
        if check().await {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    false
}

fn signal_address(session: &str) -> String {
    format!("/clasp/p2p/signal/{session}")
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs NATS and Redis; set TEST_NATS_URL and TEST_REDIS_URL"]
async fn phase4_gates_with_two_relays() {
    let Some(env) = env() else {
        eprintln!("TEST_NATS_URL or TEST_REDIS_URL not set, skipping");
        return;
    };
    let store = RedisPresence::connect(&env.redis, Duration::from_secs(TTL_SECS))
        .await
        .expect("test connects to Redis");

    let relay1 = start_pod(&env, "gate1");
    let mut relay2 = start_pod(&env, "gate2");
    let (pod1, pod2) = (pod_id(&relay1), pod_id(&relay2));
    for relay in [&relay1, &relay2] {
        let log = relay.log_with("Presence: Redis at");
        assert!(log.contains("Presence: Redis at"), "log:\n{log}");
    }
    eprintln!("pods: {pod1} and {pod2}");

    // Gate 1: a direct message to a session on another pod is delivered.
    let target = connect(&relay2).await;
    let target_session = target.session_id().expect("session id");
    let mut inbox = collect(&target, &signal_address(&target_session)).await;
    assert!(
        eventually(DEADLINE, || async {
            store.find_pod(&target_session).await.unwrap().as_deref() == Some(pod2.as_str())
        })
        .await,
        "relay 2 registers its session in Redis"
    );

    let sender = connect(&relay1).await;
    let started = Instant::now();
    sender
        .emit(&signal_address(&target_session), "offer")
        .await
        .expect("signal send");
    let got = tokio::time::timeout(DEADLINE, inbox.recv())
        .await
        .expect("the signal crosses pods")
        .expect("inbox open");
    assert_eq!(got, Value::String("offer".into()));
    eprintln!("gate 1: P2P signal relay 1 -> session on relay 2 in {:?}", started.elapsed());
    assert!(sender.last_error().is_none(), "{:?}", sender.last_error());

    // Gate 2: a client that writes on relay 1, then moves to relay 2 and
    // writes there, is accepted everywhere. Relay 2 has never seen the
    // address, so before the revision clock its first write was minted at
    // revision 1 and relay 1, holding a higher revision, dropped it.
    let ns = format!("/gate/{}", std::process::id());
    let address = format!("{ns}/x");
    let watcher = connect(&relay1).await;
    let mut seen_on_1 = collect(&watcher, &address).await;

    let writer = connect(&relay1).await;
    for i in 1..=20 {
        writer.set(&address, i as f64).await.expect("set on relay 1");
    }
    let mut last = None;
    while let Ok(Some(value)) = tokio::time::timeout(Duration::from_millis(500), seen_on_1.recv()).await {
        last = Some(value);
    }
    assert_eq!(last, Some(Value::Float(20.0)), "relay 1 holds the twentieth write");
    let old_session = writer.session_id().unwrap();
    drop(writer);

    let moved = connect(&relay2).await;
    assert_ne!(moved.session_id().unwrap(), old_session, "a reconnect is a new session");
    moved.set(&address, 99.0).await.expect("set on relay 2");
    let crossed = tokio::time::timeout(DEADLINE, async {
        loop {
            match seen_on_1.recv().await {
                Some(Value::Float(99.0)) => return true,
                Some(_) => continue,
                None => return false,
            }
        }
    })
    .await
    .unwrap_or(false);
    assert!(crossed, "relay 1 accepts the moved client's write from relay 2");
    // A fresh client, so the GET reaches the relay instead of the watcher's
    // client-side cache.
    let reader = connect(&relay1).await;
    let read_back = reader.get(&address).await.expect("get on relay 1");
    assert_eq!(read_back, Value::Float(99.0), "relay 1 state converged");
    eprintln!("gate 2: write from the moved client accepted on relay 1");

    // Gate 3: kill -9 relay 2. Nothing unregisters, so its sessions stay in
    // Redis until the TTL runs out, then disappear.
    let moved_session = moved.session_id().unwrap();
    assert_eq!(
        store.find_pod(&moved_session).await.unwrap().as_deref(),
        Some(pod2.as_str())
    );
    drop(target);
    drop(moved);
    let killed_at = Instant::now();
    relay2.kill();
    let expired = eventually(Duration::from_secs(TTL_SECS + 5), || async {
        store.find_pod(&target_session).await.unwrap().is_none()
            && store.find_pod(&moved_session).await.unwrap().is_none()
    })
    .await;
    assert!(expired, "relay 2's presence entries expire after kill -9");
    let gone_after = killed_at.elapsed();
    eprintln!("gate 3: presence entries gone {gone_after:?} after kill -9 (ttl {TTL_SECS}s)");
    assert!(gone_after <= Duration::from_secs(TTL_SECS + 2));

    // After expiry a signal to the dead session is refused, not lost.
    sender.clear_error();
    sender
        .emit(&signal_address(&target_session), "late")
        .await
        .expect("signal send");
    assert!(
        eventually(DEADLINE, || async { sender.last_error().is_some_and(|e| e.code == 404) }).await,
        "sender is told the session is gone: {:?}",
        sender.last_error()
    );
    drop(relay1);
}
