//! The queue gauges are sampled whatever the session timeout.
#![cfg(feature = "metrics")]

use std::sync::Arc;
use std::time::Duration;

use clasp_router::{Router, RouterConfig};
use clasp_test_utils::TestRouter;
use metrics_util::debugging::DebuggingRecorder;
use metrics_util::MetricKind;

/// With the idle session sweep off (`session_timeout` 0) the outbound
/// queue gauges are still sampled. The sampler used to start inside the
/// sweep's task.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn queue_gauges_are_sampled_without_a_session_timeout() {
    let recorder = DebuggingRecorder::new();
    let snapshotter = recorder.snapshotter();
    recorder
        .install()
        .expect("the only recorder in this test binary");

    let router = Arc::new(Router::new(RouterConfig {
        session_timeout: 0,
        ..Default::default()
    }));
    let _server = TestRouter::start_with_shared_router(router).await;

    let sampled = || {
        snapshotter.snapshot().into_vec().iter().any(|(key, ..)| {
            key.kind() == MetricKind::Gauge && key.key().name() == "clasp_outbound_queued_messages"
        })
    };
    // The queues are sampled every five seconds.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    while !sampled() && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert!(sampled(), "the queue gauges were never sampled");
}
