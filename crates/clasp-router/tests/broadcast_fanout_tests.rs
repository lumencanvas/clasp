//! Concurrent fan-out delivery tests.
//!
//! A broadcast to more than `CONCURRENT_BROADCAST_THRESHOLD` (10) subscribers
//! takes a distinct branch that spawns the fan-out off the caller's hot path.
//! The other integration suites connect only a handful of clients, so that
//! branch was uncovered. These tests connect more than the threshold and assert
//! every subscriber receives the update, exercising the spawned fan-out path in
//! `broadcast_to_subscriber_list`.

use clasp_client::Clasp;
use clasp_test_utils::TestRouter;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Notify;
use tokio::time::timeout;

#[tokio::test]
async fn test_set_fans_out_to_all_subscribers_above_threshold() {
    // More than the threshold (10) so the broadcast uses the spawned
    // concurrent fan-out branch rather than the inline send loop.
    const SUBSCRIBERS: usize = 16;

    let router = TestRouter::start().await;

    let received = Arc::new(AtomicUsize::new(0));
    let notify = Arc::new(Notify::new());

    let mut subscribers = Vec::with_capacity(SUBSCRIBERS);
    for i in 0..SUBSCRIBERS {
        let client = Clasp::builder(&router.url())
            .name(&format!("Sub{i}"))
            .connect()
            .await
            .unwrap_or_else(|_| panic!("subscriber {i} connect failed"));

        let received = received.clone();
        let notify = notify.clone();
        client
            .subscribe("/fanout/**", move |_, _| {
                received.fetch_add(1, Ordering::SeqCst);
                notify.notify_one();
            })
            .await
            .unwrap_or_else(|_| panic!("subscriber {i} subscribe failed"));
        subscribers.push(client);
    }

    // Give the subscriptions time to register on the router.
    tokio::time::sleep(Duration::from_millis(100)).await;

    let publisher = Clasp::connect_to(&router.url())
        .await
        .expect("publisher connect failed");
    publisher
        .set("/fanout/value", 42.0)
        .await
        .expect("set failed");

    // Wait until every subscriber has been notified, or time out.
    let start = Instant::now();
    while received.load(Ordering::SeqCst) < SUBSCRIBERS && start.elapsed() < Duration::from_secs(5)
    {
        let _ = timeout(Duration::from_millis(200), notify.notified()).await;
    }

    assert_eq!(
        received.load(Ordering::SeqCst),
        SUBSCRIBERS,
        "every subscriber above the fan-out threshold should receive the SET"
    );

    publisher.close().await;
    for s in subscribers {
        s.close().await;
    }
}
