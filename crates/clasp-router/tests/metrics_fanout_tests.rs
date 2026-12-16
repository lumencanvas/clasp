//! A fan-out records the frames it queues as sent in one go, not one by one
//! per recipient. The counts must come out the same: one sent frame per
//! subscriber reached. In its own test binary, since the recorder is global.
#![cfg(feature = "metrics")]

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use clasp_client::Clasp;
use clasp_test_utils::TestRouter;
use metrics_util::debugging::{DebugValue, DebuggingRecorder, Snapshotter};
use metrics_util::MetricKind;

const SUBSCRIBERS: usize = 3;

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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_fanout_counts_one_sent_frame_per_subscriber() {
    let recorder = DebuggingRecorder::new();
    let snapshotter = recorder.snapshotter();
    recorder
        .install()
        .expect("the only recorder in this test binary");

    let router = TestRouter::start().await;
    let received = Arc::new(AtomicUsize::new(0));
    let mut subscribers = Vec::new();
    for _ in 0..SUBSCRIBERS {
        let client = Clasp::connect_to(&router.url()).await.unwrap();
        let received = Arc::clone(&received);
        client
            .subscribe("/f/**", move |_, _| {
                received.fetch_add(1, Ordering::SeqCst);
            })
            .await
            .unwrap();
        subscribers.push(client);
    }
    let publisher = Clasp::connect_to(&router.url()).await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;

    let frames = || counter(&snapshotter, "clasp_frames_sent_total", None);
    let bytes = || counter(&snapshotter, "clasp_bytes_sent_total", None);
    let fanout = || {
        counter(
            &snapshotter,
            "clasp_deliveries_total",
            Some(("path", "fanout")),
        )
    };
    let (frames_before, bytes_before, fanout_before) = (frames(), bytes(), fanout());

    publisher.emit("/f/e", 7).await.unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while received.load(Ordering::SeqCst) < SUBSCRIBERS && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(received.load(Ordering::SeqCst), SUBSCRIBERS);
    tokio::time::sleep(Duration::from_millis(100)).await;

    assert_eq!(fanout() - fanout_before, SUBSCRIBERS as u64);
    let sent = frames() - frames_before;
    assert!(
        sent >= SUBSCRIBERS as u64,
        "each delivered frame counts as sent: {sent} for {SUBSCRIBERS} subscribers"
    );
    assert!(
        bytes() - bytes_before >= sent * 4,
        "every sent frame counts its bytes"
    );
}
