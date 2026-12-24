//! Tests for the bus's health report and its subscription buffers. They
//! need a NATS server and are ignored by default.

use super::*;
const URL: &str = "nats://localhost:4222";

#[tokio::test]
#[ignore = "requires a NATS server at nats://localhost:4222"]
async fn health_reports_a_live_connection() {
    let (bus, _rx) = NatsSignalBus::connect(URL, "pod-health").await.unwrap();
    let health = bus.health();
    assert!(health.connected);
    assert_eq!(health.reconnects, 0);
    assert_eq!(health.dropped_publishes, 0);
    assert_eq!(health.slow_consumer_events, 0);
}

/// A pod that does not drain its inbound channel makes the NATS client
/// drop messages past the bus's subscription buffer (SUBSCRIPTION_CAPACITY,
/// which replaces the capacity on the options); the bus counts those
/// slow-consumer events. With the client's default of 65,536 this flood
/// would sit in the buffer and nothing would be counted.
#[tokio::test]
#[ignore = "requires a NATS server at nats://localhost:4222"]
async fn slow_consumer_events_are_counted_against_real_nats() {
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    let url = "nats://localhost:4222";
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let subject = format!("clasptest{nonce}x{}.slow", std::process::id());

    // A one-signal inbound channel that the test never drains: the reader
    // stalls on the second signal and the subscription buffer fills. The
    // capacity asked for here is replaced by the bus's own.
    let options = async_nats::ConnectOptions::new().subscription_capacity(1_000_000);
    let (receiver, _rx_never_drained) =
        NatsSignalBus::connect_with_options(url, "slow-rx", options, 1)
            .await
            .unwrap();
    let (publisher, _rx_pub) = NatsSignalBus::connect(url, "slow-tx").await.unwrap();

    receiver.subscribe(&subject).await.unwrap();
    receiver.client.flush().await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(receiver.slow_consumer_events(), 0);

    for _ in 0..(SUBSCRIPTION_CAPACITY * 3) {
        publisher
            .publish(&subject, Bytes::from_static(b"flood"))
            .await
            .unwrap();
    }
    publisher.client.flush().await.unwrap();

    let start = std::time::Instant::now();
    while receiver.slow_consumer_events() == 0 && start.elapsed() < Duration::from_secs(5) {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        receiver.slow_consumer_events() > 0,
        "a stalled pod should surface slow-consumer events"
    );
}
