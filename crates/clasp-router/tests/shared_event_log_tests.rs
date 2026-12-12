//! Two routers sharing an event log on NATS JetStream.
//!
//! Ignored by default; they need a NATS server with JetStream. To run:
//!
//! ```bash
//! docker run --rm -d -p 4222:4222 nats:2.11-alpine -js
//! TEST_NATS_URL=nats://127.0.0.1:4222 \
//!     cargo test -p clasp-router --features nats --test shared_event_log_tests -- --ignored
//! ```

#![cfg(feature = "nats")]

use clasp_bus::{async_nats, JetStreamLog, JetStreamLogConfig, NatsSignalBus};
use clasp_client::Clasp;
use clasp_core::Value;
use clasp_router::{EventLog, Router, RouterConfig};
use clasp_test_utils::{wait_for, TestRouter, ValueCollector};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Duration;

const WAIT: Duration = Duration::from_secs(10);

fn nats_url() -> String {
    std::env::var("TEST_NATS_URL").unwrap_or_else(|_| "nats://localhost:4222".to_string())
}

/// A stream and subject root of its own per test.
fn log_config() -> JetStreamLogConfig {
    static N: AtomicU32 = AtomicU32::new(0);
    let tag = format!(
        "{}_{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    );
    JetStreamLogConfig {
        stream: format!("CLASP_ROUTER_TEST_{tag}"),
        subject_root: format!("clasp-log-router-test-{tag}"),
        memory: true,
        ..Default::default()
    }
}

struct Pod {
    log: Arc<EventLog>,
    server: TestRouter,
}

impl Pod {
    async fn start(name: &str, config: &JetStreamLogConfig) -> Self {
        Self::start_logging(name, config, "/chat/**").await
    }

    /// A pod that logs `pattern`. The signal bus is shared by every test,
    /// so a test whose events travel over it uses a prefix of its own.
    ///
    /// The pod id gets the test's stream name as a suffix. Every pod on the
    /// bus hears every other pod's state requests, and a receiver drops
    /// duplicates by (pod id, sequence), so two tests' `pod-b`s on one
    /// server would pass as one pod and lose each other's signals. Real pod
    /// ids are unique per process.
    async fn start_logging(name: &str, config: &JetStreamLogConfig, pattern: &str) -> Self {
        let url = nats_url();
        let name = format!("{name}-{}", config.stream);
        let name = name.as_str();
        let (bus, inbound) = NatsSignalBus::connect(&url, name).await.expect("NATS bus");
        let client = async_nats::connect(&url).await.expect("NATS");
        let log = JetStreamLog::open(client, config.clone())
            .await
            .expect("event log stream");
        let event_log = Arc::new(EventLog::shared(&[pattern.to_string()], Arc::new(log)).unwrap());
        let router = Arc::new(
            Router::new(RouterConfig {
                rate_limit_burst: 0,
                rate_limiting_enabled: false,
                ..Default::default()
            })
            .with_pod_id(name)
            .with_signal_bus(Arc::new(bus), inbound)
            .with_event_log(Arc::clone(&event_log)),
        );
        let server = TestRouter::start_with_shared_router(router).await;
        Self {
            log: event_log,
            server,
        }
    }

    async fn client(&self) -> Clasp {
        self.server.connect_client().await.expect("client")
    }

    /// The newest event this pod has delivered.
    fn last_seq(&self) -> u64 {
        self.log.last_seq()
    }
}

async fn delete_stream(config: &JetStreamLogConfig) {
    let client = async_nats::connect(nats_url()).await.unwrap();
    let _ = async_nats::jetstream::new(client)
        .delete_stream(&config.stream)
        .await;
}

async fn until(check: impl Fn() -> bool) -> bool {
    let check = &check;
    wait_for(|| async move { check() }, Duration::from_millis(10), WAIT).await
}

fn addresses(collector: &ValueCollector) -> Vec<String> {
    collector.values().into_iter().map(|(a, _)| a).collect()
}

/// The phase 5 gate across pods: a subscriber on pod A goes away, events
/// are published on pod B, and the subscriber comes back on pod B (or A)
/// with its cursor and gets exactly what it missed.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires a NATS server with JetStream; set TEST_NATS_URL"]
async fn a_subscriber_resumes_on_another_pod() {
    let config = log_config();
    let a = Pod::start("pod-a", &config).await;
    let b = Pod::start("pod-b", &config).await;

    let subscriber = a.client().await;
    let first = ValueCollector::new();
    let id = subscriber
        .subscribe_resumable("/chat/**", None, first.callback_ref())
        .await
        .unwrap();
    assert!(until(|| subscriber.cursor(id).is_some()).await);

    let writer = b.client().await;
    writer.emit("/chat/1", Value::Int(1)).await.unwrap();
    assert!(first.wait_for_count(1, WAIT).await, "live across pods");
    assert!(until(|| subscriber.cursor(id) == Some(a.last_seq())).await);
    let cursor = subscriber.cursor(id).unwrap();
    subscriber.close().await;

    writer.emit("/chat/2", Value::Int(2)).await.unwrap();
    writer.emit("/lights/1", Value::Int(0)).await.unwrap();
    writer.emit("/chat/3", Value::Int(3)).await.unwrap();
    assert!(
        until(|| b.last_seq() == cursor + 2).await,
        "two more logged"
    );

    for pod in [&b, &a] {
        let back = pod.client().await;
        let missed = ValueCollector::new();
        let id = back
            .subscribe_resumable("/chat/**", Some(cursor), missed.callback_ref())
            .await
            .unwrap();
        assert!(missed.wait_for_count(2, WAIT).await);
        assert!(until(|| back.cursor(id) == Some(cursor + 2)).await);
        assert_eq!(addresses(&missed), vec!["/chat/2", "/chat/3"]);
        assert!(back.last_error().is_none(), "no expired cursor");
        back.close().await;
    }

    writer.close().await;
    delete_stream(&config).await;
}

/// Every subscriber gets a logged event once, wherever it was published:
/// the event goes through the log only, not also over the signal bus, and
/// its author does not get it back.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires a NATS server with JetStream; set TEST_NATS_URL"]
async fn logged_events_reach_each_subscriber_once() {
    let config = log_config();
    let a = Pod::start("pod-a", &config).await;
    let b = Pod::start("pod-b", &config).await;

    let plain_a = a.client().await;
    let plain_b = b.client().await;
    let resumable_b = b.client().await;
    let writer = a.client().await;
    let (pa, pb, rb, w) = (
        ValueCollector::new(),
        ValueCollector::new(),
        ValueCollector::new(),
        ValueCollector::new(),
    );
    plain_a
        .subscribe("/chat/**", pa.callback_ref())
        .await
        .unwrap();
    plain_b
        .subscribe("/chat/**", pb.callback_ref())
        .await
        .unwrap();
    let id = resumable_b
        .subscribe_resumable("/chat/**", None, rb.callback_ref())
        .await
        .unwrap();
    writer
        .subscribe("/chat/**", w.callback_ref())
        .await
        .unwrap();
    assert!(until(|| resumable_b.cursor(id).is_some()).await);
    // Plain subscriptions have no ACK to wait for; a round trip orders them.
    for client in [&plain_a, &plain_b, &writer] {
        client.set("/sync", Value::Int(0)).await.unwrap();
        let _ = client.get("/sync").await;
    }

    for i in 0..5 {
        writer
            .emit(&format!("/chat/{i}"), Value::Int(i))
            .await
            .unwrap();
    }
    for collector in [&pa, &pb, &rb] {
        assert!(collector.wait_for_count(5, WAIT).await);
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    let expected: Vec<String> = (0..5).map(|i| format!("/chat/{i}")).collect();
    assert_eq!(addresses(&pa), expected, "plain, same pod");
    assert_eq!(addresses(&pb), expected, "plain, other pod");
    assert_eq!(addresses(&rb), expected, "resumable, other pod");
    assert_eq!(w.count(), 0, "no echo to the author");

    for client in [plain_a, plain_b, resumable_b, writer] {
        client.close().await;
    }
    delete_stream(&config).await;
}

/// A catch-up while events keep arriving from another pod delivers every
/// event once, in order.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires a NATS server with JetStream; set TEST_NATS_URL"]
async fn a_catch_up_under_live_traffic_from_another_pod_stays_in_order() {
    let config = log_config();
    let a = Pod::start("pod-a", &config).await;
    let b = Pod::start("pod-b", &config).await;
    const N: i64 = 400;

    let writer = b.client().await;
    let start = b.last_seq();
    for i in 0..N / 2 {
        writer.emit("/chat/x", Value::Int(i)).await.unwrap();
    }
    let rest = tokio::spawn(async move {
        for i in N / 2..N {
            writer.emit("/chat/x", Value::Int(i)).await.unwrap();
        }
        writer
    });

    let reader = a.client().await;
    let got = ValueCollector::new();
    reader
        .subscribe_resumable("/chat/**", Some(start), got.callback_ref())
        .await
        .unwrap();
    let writer = rest.await.unwrap();
    assert!(
        got.wait_for_count(N as u32, WAIT).await,
        "got {}",
        got.count()
    );
    tokio::time::sleep(Duration::from_millis(200)).await;
    let values: Vec<Value> = got.values().into_iter().map(|(_, v)| v).collect();
    assert_eq!(values, (0..N).map(Value::Int).collect::<Vec<_>>());

    reader.close().await;
    writer.close().await;
    delete_stream(&config).await;
}

/// A cursor older than the stream's retention gets a 410, then what the
/// stream still holds, on any pod.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires a NATS server with JetStream; set TEST_NATS_URL"]
async fn an_expired_cursor_is_reported_on_another_pod() {
    let config = JetStreamLogConfig {
        max_age: Duration::from_secs(1),
        ..log_config()
    };
    let a = Pod::start("pod-a", &config).await;
    let b = Pod::start("pod-b", &config).await;
    let stream = JetStreamLog::open(
        async_nats::connect(nats_url()).await.unwrap(),
        config.clone(),
    )
    .await
    .unwrap();

    let writer = a.client().await;
    let start = a.last_seq();
    writer.emit("/chat/1", Value::Int(1)).await.unwrap();
    writer.emit("/chat/2", Value::Int(2)).await.unwrap();
    assert!(until(|| a.last_seq() == start + 2).await);
    // Wait for the stream to age both out.
    let mut evicted = false;
    for _ in 0..100 {
        if stream.bounds().await.unwrap().first > start + 2 {
            evicted = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(evicted, "the stream drops events older than max_age");
    writer.emit("/chat/3", Value::Int(3)).await.unwrap();
    assert!(until(|| b.last_seq() == start + 3).await);

    let reader = b.client().await;
    let got = ValueCollector::new();
    reader
        .subscribe_resumable("/chat/**", Some(start + 1), got.callback_ref())
        .await
        .unwrap();
    assert!(got.wait_for_count(1, WAIT).await);
    assert!(until(|| reader.last_error().is_some()).await);
    assert_eq!(reader.last_error().unwrap().code, 410);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(addresses(&got), vec!["/chat/3"]);

    reader.close().await;
    writer.close().await;
    delete_stream(&config).await;
}

/// An event whose PUBLISH fits in a frame but whose LOGGED form (8 bytes
/// more) does not is delivered unlogged across pods. It used to be logged,
/// fail to decode on every pod and reach no one.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires a NATS server with JetStream; set TEST_NATS_URL"]
async fn an_event_too_large_to_log_still_reaches_other_pods() {
    let config = log_config();
    // Not /chat: the big event travels over the bus every test shares.
    let a = Pod::start_logging("pod-a", &config, "/big/**").await;
    let b = Pod::start_logging("pod-b", &config, "/big/**").await;

    let subscriber = a.client().await;
    let got = ValueCollector::new();
    subscriber
        .subscribe_resumable("/big/**", None, got.callback_ref())
        .await
        .unwrap();
    let writer = b.client().await;
    tokio::time::sleep(Duration::from_millis(300)).await;

    // The largest string an emit can carry on this address.
    let mut len = clasp_core::frame::MAX_PAYLOAD_SIZE - 128;
    let address = "/big/one";
    let fits = |len: usize| {
        let msg = clasp_core::Message::Publish(clasp_core::PublishMessage {
            address: address.to_string(),
            signal: Some(clasp_core::SignalType::Event),
            value: None,
            payload: Some(Value::String("x".repeat(len))),
            samples: None,
            rate: None,
            id: None,
            phase: None,
            timestamp: Some(0),
            timeline: None,
        });
        clasp_core::codec::encode(&msg).is_ok()
    };
    while fits(len + 1) {
        len += 1;
    }
    writer
        .emit(address, Value::String("x".repeat(len)))
        .await
        .unwrap();
    writer.emit("/big/after", Value::Int(1)).await.unwrap();

    // The big one travels over the bus, the other through the log, so the
    // two may arrive in either order.
    assert!(got.wait_for_count(2, WAIT).await, "both events arrive");
    let mut seen = addresses(&got);
    seen.sort();
    assert_eq!(seen, vec!["/big/after", "/big/one"]);

    subscriber.close().await;
    writer.close().await;
    delete_stream(&config).await;
}
