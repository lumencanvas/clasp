//! Subscriptions with `max_rate` and `epsilon`, through a router, and kept
//! across a reconnect.

use clasp_client::{ClaspBuilder, SubscribeLimits};
use clasp_test_utils::{wait_for, Proxy, TestRouter, ValueCollector};
use std::sync::Arc;
use std::time::Duration;

const WAIT: Duration = Duration::from_secs(10);

fn numbers(collector: &ValueCollector) -> Vec<f64> {
    collector
        .values()
        .into_iter()
        .filter_map(|(_, value)| value.as_f64())
        .collect()
}

#[tokio::test]
async fn epsilon_reaches_the_router() {
    let server = TestRouter::start().await;
    let client = server.connect_client().await.unwrap();
    let collector = ValueCollector::new();
    client
        .subscribe_with(
            "/fader/**",
            SubscribeLimits::epsilon(1.0),
            collector.callback_ref(),
        )
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;

    let writer = server.connect_client().await.unwrap();
    for i in 0..=30 {
        writer.set("/fader/1", f64::from(i) * 0.1).await.unwrap();
        tokio::time::sleep(Duration::from_millis(3)).await;
    }
    assert!(collector.wait_for_count(4, WAIT).await);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(numbers(&collector), [0.0, 1.0, 2.0, 3.0]);
}

#[tokio::test]
async fn limits_are_sent_again_after_a_reconnect() {
    let server = TestRouter::start().await;
    let proxy = Proxy::start(server.port()).await;
    let client = Arc::new(
        ClaspBuilder::new(&proxy.url())
            .reconnect(true)
            .reconnect_interval(50)
            .connect()
            .await
            .unwrap(),
    );
    client.start_reconnect_loop();
    let collector = ValueCollector::new();
    client
        .subscribe_with(
            "/fader/**",
            SubscribeLimits::max_rate(2),
            collector.callback_ref(),
        )
        .await
        .unwrap();

    proxy.cut();
    let check = || !client.is_connected();
    assert!(wait_for(|| async { check() }, Duration::from_millis(10), WAIT).await);
    proxy.restore().await;
    let check = || client.is_connected();
    assert!(wait_for(|| async { check() }, Duration::from_millis(10), WAIT).await);
    tokio::time::sleep(Duration::from_millis(200)).await;

    // 50 updates in about half a second, at 2 a second: the first, at most
    // one more in between, and the last.
    let writer = server.connect_client().await.unwrap();
    for i in 0..50 {
        writer.set("/fader/1", f64::from(i)).await.unwrap();
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    tokio::time::sleep(Duration::from_millis(800)).await;
    let got = numbers(&collector);
    assert_eq!(got.last(), Some(&49.0), "{got:?}");
    assert!(got.len() <= 3, "{got:?}");

    client.close().await;
}
