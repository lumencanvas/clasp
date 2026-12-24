//! Where a pod's consumer of a shared event log starts.
//!
//! Ignored by default; they need a NATS server with JetStream. To run:
//!
//! ```bash
//! nats-server -js
//! TEST_NATS_URL=nats://127.0.0.1:4222 \
//!     cargo test -p clasp-router --features nats --test shared_event_log_start_tests -- --ignored
//! ```

#![cfg(feature = "nats")]

use clasp_bus::async_nats::{self, jetstream, jetstream::consumer::DeliverPolicy};
use clasp_bus::{JetStreamLog, JetStreamLogConfig, NatsSignalBus};
use clasp_client::Clasp;
use clasp_core::{codec, Address, Message, PublishMessage, SignalType, Value};
use clasp_router::{EventLog, MultiProtocolConfig, Router, RouterConfig};
use clasp_test_utils::{find_available_port, wait_for, ValueCollector};
use futures::StreamExt;
use std::sync::Arc;
use std::time::Duration;

const WAIT: Duration = Duration::from_secs(10);

fn nats_url() -> String {
    std::env::var("TEST_NATS_URL").unwrap_or_else(|_| "nats://localhost:4222".to_string())
}

fn event(n: i64) -> bytes::Bytes {
    codec::encode(&Message::Publish(PublishMessage {
        address: "/chat/x".into(),
        signal: Some(SignalType::Event),
        value: Some(Value::Int(n)),
        payload: None,
        samples: None,
        rate: None,
        id: None,
        phase: None,
        timestamp: None,
        timeline: None,
    }))
    .unwrap()
}

/// The start sequence of each consumer on `stream`.
async fn consumer_starts(js: &jetstream::Context, stream: &str) -> Vec<u64> {
    let Ok(stream) = js.get_stream(stream).await else {
        return Vec::new();
    };
    let mut starts = Vec::new();
    let mut consumers = stream.consumers();
    while let Some(Ok(info)) = consumers.next().await {
        if let DeliverPolicy::ByStartSequence { start_sequence } = info.config.deliver_policy {
            starts.push(start_sequence);
        }
    }
    starts
}

/// A pod served with `serve_all` delivers only what is logged after it
/// starts: its consumer, made when a subscription first needs it, begins
/// after the events already in the stream, not at the first one. (Its
/// WebSocket serve used to note the stream's end on a task of its own,
/// after the consumer had already started at 1.)
#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires a NATS server with JetStream; set TEST_NATS_URL"]
async fn serve_all_starts_the_consumer_after_the_events_already_logged() {
    let tag = std::process::id();
    let config = JetStreamLogConfig {
        stream: format!("CLASP_START_TEST_{tag}"),
        subject_root: format!("clasp-log-start-test-{tag}"),
        memory: true,
        ..Default::default()
    };
    let client = async_nats::connect(nats_url()).await.expect("NATS");
    let log = Arc::new(
        JetStreamLog::open(client.clone(), config.clone())
            .await
            .expect("event log stream"),
    );
    let subject =
        clasp_bus::publish_subject(&config.subject_root, &Address::parse("/chat/x").unwrap());
    for n in 0..3 {
        log.append(&subject, event(n), &format!("seed-{n}"), "seed")
            .await
            .expect("append");
    }

    let name = format!("start-pod-{tag}");
    let (bus, inbound) = NatsSignalBus::connect(&nats_url(), &name)
        .await
        .expect("NATS bus");
    let event_log = Arc::new(EventLog::shared(&["/chat/**".to_string()], log).unwrap());
    let router = Arc::new(
        Router::new(RouterConfig::default())
            .with_pod_id(&name)
            .with_signal_bus(Arc::new(bus), inbound)
            .with_event_log(event_log),
    );
    // The other fields only exist with their transport features enabled.
    let addr = format!("127.0.0.1:{}", find_available_port().await);
    #[allow(clippy::needless_update)]
    let serve = MultiProtocolConfig {
        websocket_addr: Some(addr.clone()),
        ..Default::default()
    };
    let serving = {
        let router = Arc::clone(&router);
        tokio::spawn(async move { router.serve_all(serve).await })
    };

    let js = jetstream::new(client);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(
        consumer_starts(&js, &config.stream).await.is_empty(),
        "no consumer while no subscription needs one"
    );
    let url = format!("ws://{addr}");
    let mut connected = None;
    for _ in 0..50 {
        if let Ok(client) = Clasp::connect_to(&url).await {
            connected = Some(client);
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let subscriber = connected.expect("client");
    let got = ValueCollector::new();
    subscriber
        .subscribe("/chat/**", got.callback_ref())
        .await
        .unwrap();
    let made = wait_for(
        || async { !consumer_starts(&js, &config.stream).await.is_empty() },
        Duration::from_millis(20),
        WAIT,
    )
    .await;
    assert!(made, "the pod made its consumer");
    assert_eq!(
        consumer_starts(&js, &config.stream).await,
        vec![4],
        "the consumer starts after the three events already logged"
    );

    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(got.values().is_empty(), "none of the events logged before");
    subscriber.close().await;
    router.stop();
    let _ = tokio::time::timeout(Duration::from_secs(2), serving).await;
    let _ = js.delete_stream(&config.stream).await;
}
