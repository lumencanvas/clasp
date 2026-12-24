//! Router pods that share an event log on NATS JetStream, for the tests
//! that need a NATS server (ignored by default; see each test file).

#![allow(dead_code)]

use clasp_bus::{async_nats, JetStreamLog, JetStreamLogConfig, NatsSignalBus};
use clasp_client::Clasp;
use clasp_router::{EventLog, Router, RouterConfig};
use clasp_test_utils::{wait_for, TestRouter};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Duration;

pub const WAIT: Duration = Duration::from_secs(10);

pub fn nats_url() -> String {
    std::env::var("TEST_NATS_URL").unwrap_or_else(|_| "nats://localhost:4222".to_string())
}

/// A stream and subject root of its own per test.
pub fn log_config() -> JetStreamLogConfig {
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

pub struct Pod {
    pub log: Arc<EventLog>,
    pub server: TestRouter,
}

impl Pod {
    pub async fn start(name: &str, config: &JetStreamLogConfig) -> Self {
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
    pub async fn start_logging(name: &str, config: &JetStreamLogConfig, pattern: &str) -> Self {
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

    pub async fn client(&self) -> Clasp {
        self.server.connect_client().await.expect("client")
    }

    /// The newest event this pod has delivered.
    pub fn last_seq(&self) -> u64 {
        self.log.last_seq()
    }
}

pub async fn delete_stream(config: &JetStreamLogConfig) {
    let client = async_nats::connect(nats_url()).await.unwrap();
    let _ = async_nats::jetstream::new(client)
        .delete_stream(&config.stream)
        .await;
}

pub async fn until(check: impl Fn() -> bool) -> bool {
    let check = &check;
    wait_for(|| async move { check() }, Duration::from_millis(10), WAIT).await
}

/// Wait until the stream's newest event is `seq`. A pod reads only the
/// namespaces its subscriptions need, so the `last_seq` of a pod without a
/// subscriber says nothing about what was logged.
pub async fn logged(config: &JetStreamLogConfig, seq: u64) -> bool {
    let client = async_nats::connect(nats_url()).await.unwrap();
    let log = JetStreamLog::open(client, config.clone()).await.unwrap();
    let log = &log;
    wait_for(
        || async move { log.bounds().await.is_ok_and(|b| b.last == seq) },
        Duration::from_millis(10),
        WAIT,
    )
    .await
}
