//! Event replay on the real relay binary: `--replay-pattern` logs events, and
//! a client that resubscribes with its cursor gets the ones it missed.
//!
//! The cluster test is ignored by default and gated on `TEST_NATS_URL`; it
//! needs JetStream. To run it:
//!
//! ```bash
//! docker run --rm -d --name clasp-nats-test -p 4222:4222 nats:2.11-alpine -js
//! TEST_NATS_URL=nats://127.0.0.1:4222 \
//!     cargo test --features nats --test replay_test -- --ignored --nocapture
//! ```

#![cfg(unix)]

mod common;

use clasp_client::Clasp;
use clasp_core::Value;
use common::RelayProcess;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const WAIT: Duration = Duration::from_secs(10);

async fn connect(relay: &RelayProcess) -> Clasp {
    Clasp::builder(&relay.url())
        .reconnect(false)
        .connect()
        .await
        .expect("connect")
}

type Seen = Arc<Mutex<Vec<String>>>;

/// Subscribe with a resume cursor and record the addresses delivered.
async fn resumable(client: &Clasp, pattern: &str, after: Option<u64>) -> (u32, Seen) {
    let seen: Seen = Arc::default();
    let sink = Arc::clone(&seen);
    let id = client
        .subscribe_resumable(pattern, after, move |_, address| {
            sink.lock().unwrap().push(address.to_string())
        })
        .await
        .expect("subscribe");
    (id, seen)
}

async fn until(check: impl Fn() -> bool) -> bool {
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline {
        if check() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    false
}

fn seen(seen: &Seen) -> Vec<String> {
    seen.lock().unwrap().clone()
}

/// Subscribe on `on`, go away after one event, have `writer` publish two
/// more, and come back on `back` with the cursor.
async fn resume_across(
    on: &RelayProcess,
    writer_on: &RelayProcess,
    back_on: &RelayProcess,
    ns: &str,
) {
    let pattern = format!("{ns}/**");
    let subscriber = connect(on).await;
    let (id, first) = resumable(&subscriber, &pattern, None).await;
    assert!(
        until(|| subscriber.cursor(id).is_some()).await,
        "catch-up ACK"
    );

    let writer = connect(writer_on).await;
    // A second subscriber that stays connected shows when the events are in.
    let watcher = connect(back_on).await;
    let (watch_id, watched) = resumable(&watcher, &pattern, None).await;
    assert!(until(|| watcher.cursor(watch_id).is_some()).await);

    writer
        .emit(&format!("{ns}/1"), Value::Int(1))
        .await
        .unwrap();
    assert!(until(|| seen(&first).len() == 1).await, "live delivery");
    let cursor = subscriber.cursor(id).expect("cursor after an event");
    subscriber.close().await;

    writer
        .emit(&format!("{ns}/2"), Value::Int(2))
        .await
        .unwrap();
    writer
        .emit(&format!("{ns}/3"), Value::Int(3))
        .await
        .unwrap();
    assert!(until(|| seen(&watched).len() == 3).await);

    let back = connect(back_on).await;
    let (back_id, missed) = resumable(&back, &pattern, Some(cursor)).await;
    assert!(
        until(|| seen(&missed).len() == 2).await,
        "got {:?}",
        seen(&missed)
    );
    assert!(until(|| back.cursor(back_id) == watcher.cursor(watch_id)).await);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(seen(&missed), vec![format!("{ns}/2"), format!("{ns}/3")]);
    assert!(back.last_error().is_none(), "no expired cursor");

    for client in [back, watcher, writer] {
        client.close().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_single_relay_replays_from_memory() {
    let relay = RelayProcess::start(&["--replay-pattern", "/replay/**"]);
    let log = relay.log_with("Event log: in memory");
    assert!(log.contains("Event log: in memory"), "log:\n{log}");
    resume_across(&relay, &relay, &relay, "/replay/single").await;
}

#[tokio::test]
async fn without_replay_patterns_there_is_no_event_log() {
    let relay = RelayProcess::start(&[]);
    assert!(!relay.log().contains("Event log:"), "log:\n{}", relay.log());
}

#[cfg(feature = "nats")]
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a NATS server with JetStream; set TEST_NATS_URL"]
async fn a_client_resumes_on_another_relay() {
    let Ok(nats_url) = std::env::var("TEST_NATS_URL") else {
        eprintln!("TEST_NATS_URL not set, skipping");
        return;
    };
    let args = [
        "--nats-url",
        nats_url.as_str(),
        "--replay-pattern",
        "/replay/**",
    ];
    let relay1 = RelayProcess::start(&args);
    let relay2 = RelayProcess::start(&args);
    for relay in [&relay1, &relay2] {
        let log = relay.log_with("Event log: JetStream stream CLASP_EVENTS");
        assert!(
            log.contains("Event log: JetStream stream CLASP_EVENTS"),
            "log:\n{log}"
        );
    }
    // A namespace of its own so reruns against the same stream do not mix.
    let ns = format!("/replay/cluster-{}", std::process::id());
    resume_across(&relay1, &relay2, &relay2, &ns).await;
}
