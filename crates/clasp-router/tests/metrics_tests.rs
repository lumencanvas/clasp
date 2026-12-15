//! The router's metrics: a short session records frames in and out,
//! deliveries by path, handshakes and queue depths. Coalescing needs a
//! full queue, which this session does not reach, so it is not checked.
#![cfg(feature = "metrics")]

use std::time::Duration;

use clasp_client::Clasp;
use clasp_test_utils::TestRouter;
use metrics_util::debugging::{DebugValue, DebuggingRecorder, Snapshotter};
use metrics_util::MetricKind;

/// The sum of a counter's series whose labels include `label`.
fn counter(snapshotter: &Snapshotter, name: &str, label: Option<(&str, &str)>) -> u64 {
    snapshotter
        .snapshot()
        .into_vec()
        .into_iter()
        .filter(|(key, ..)| key.kind() == MetricKind::Counter && key.key().name() == name)
        .filter(|(key, ..)| {
            label.is_none_or(|(k, v)| key.key().labels().any(|l| l.key() == k && l.value() == v))
        })
        .map(|(.., value)| match value {
            DebugValue::Counter(n) => n,
            _ => 0,
        })
        .sum()
}

fn recorded(snapshotter: &Snapshotter, name: &str, kind: MetricKind) -> bool {
    snapshotter
        .snapshot()
        .into_vec()
        .iter()
        .any(|(key, ..)| key.kind() == kind && key.key().name() == name)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_short_session_records_the_new_metrics() {
    let recorder = DebuggingRecorder::new();
    let snapshotter = recorder.snapshotter();
    recorder
        .install()
        .expect("the only recorder in this test binary");

    let router = TestRouter::start().await;
    let subscriber = Clasp::connect_to(&router.url()).await.unwrap();
    subscriber.subscribe("/m/**", |_, _| {}).await.unwrap();
    let publisher = Clasp::connect_to(&router.url()).await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    publisher.set("/m/x", 1.0).await.unwrap();
    publisher.emit("/m/e", 2).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;

    let c = |name, label| counter(&snapshotter, name, label);
    // Two HELLOs, a SUBSCRIBE, a SET and a PUBLISH at least.
    assert!(c("clasp_frames_received_total", None) >= 5);
    assert!(c("clasp_bytes_received_total", None) > 0);
    assert!(c("clasp_frames_sent_total", None) >= 4);
    assert!(c("clasp_bytes_sent_total", None) > 0);
    assert!(c("clasp_deliveries_total", Some(("path", "fanout"))) >= 2);
    assert!(c("clasp_deliveries_total", Some(("path", "snapshot"))) >= 2);
    assert!(c("clasp_deliveries_total", Some(("path", "reply"))) >= 1);
    assert!(c("clasp_ws_handshakes_total", Some(("outcome", "upgraded"))) >= 2);
    assert!(recorded(
        &snapshotter,
        "clasp_ws_handshake_seconds",
        MetricKind::Histogram
    ));

    // The queues are sampled every few seconds.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    while !recorded(
        &snapshotter,
        "clasp_outbound_queued_messages",
        MetricKind::Gauge,
    ) && tokio::time::Instant::now() < deadline
    {
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert!(recorded(
        &snapshotter,
        "clasp_outbound_queue_max_bytes",
        MetricKind::Gauge
    ));
}
