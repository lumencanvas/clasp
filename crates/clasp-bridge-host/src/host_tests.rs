use super::*;
use crate::fake::{set, until, Fake};
use clasp_core::Value;
use clasp_test_utils::{TestRouter, ValueCollector};
use std::collections::HashMap;

fn osc(id: &str) -> HostedBridge {
    serde_json::from_value(serde_json::json!({"id": id, "protocol": "osc"})).unwrap()
}

struct Rig {
    router: TestRouter,
    fakes: Arc<Mutex<HashMap<String, Fake>>>,
    host: Host,
}

impl Rig {
    async fn new() -> Self {
        let router = TestRouter::start().await;
        let url = router.url();
        let connect: Connect = Arc::new(move |_who| {
            let url = url.clone();
            Box::pin(async move {
                Clasp::connect_to(&url)
                    .await
                    .map(Arc::new)
                    .map_err(|e| e.to_string())
            })
        });
        let fakes: Arc<Mutex<HashMap<String, Fake>>> = Arc::default();
        let made = Arc::clone(&fakes);
        let make: Make = Arc::new(move |bridge: &HostedBridge| {
            if bridge.label.as_deref() == Some("bad") {
                return Err(HostError::Config("no such interface".into()));
            }
            Ok(made.lock().entry(bridge.id.clone()).or_default().bridge())
        });
        let host = Host::new(connect).with_make(make).with_backoff(Backoff {
            first: Duration::from_millis(20),
            max: Duration::from_millis(80),
            healthy: Duration::from_secs(30),
        });
        Self {
            router,
            fakes,
            host,
        }
    }

    fn fake(&self, id: &str) -> Fake {
        self.fakes.lock().entry(id.to_string()).or_default().clone()
    }

    fn phase(&self, id: &str) -> Phase {
        self.host.status(id).expect("listed").phase
    }

    async fn until_running(&self, id: &str) {
        assert!(
            until(|| matches!(self.phase(id), Phase::Running { .. })).await,
            "{id} never ran: {:?}",
            self.host.status(id)
        );
    }
}

fn starts(fake: &Fake) -> u32 {
    fake.starts.load(Ordering::SeqCst)
}

#[tokio::test]
async fn applied_bridges_run_and_only_changed_ones_restart() {
    let rig = Rig::new().await;
    let seen = ValueCollector::new();
    let app = rig.router.connect_client().await.unwrap();
    app.subscribe("/fake/**", seen.callback_ref())
        .await
        .unwrap();

    rig.host.apply(vec![osc("a"), osc("b")]).await;
    rig.until_running("a").await;
    rig.until_running("b").await;
    let a = rig.fake("a");
    a.send(set("/fake/x", Value::Int(1))).await;
    assert!(seen.wait_for_count(1, Duration::from_secs(5)).await);
    assert!(until(|| rig.host.status("a").unwrap().counts.to_router == 1).await);
    assert_eq!(
        rig.host.status("a").unwrap().namespace.as_deref(),
        Some("/fake")
    );

    // The same set again changes nothing; a changed one starts again with
    // fresh counts, a removed one stops.
    rig.host.apply(vec![osc("a"), osc("b")]).await;
    let mut changed = osc("a");
    changed.output = Some("127.0.0.1:9001".into());
    rig.host.apply(vec![changed.clone(), osc("b")]).await;
    rig.until_running("a").await;
    assert_eq!(starts(&a), 2);
    assert_eq!(rig.host.status("a").unwrap().counts.to_router, 0);
    assert_eq!(starts(&rig.fake("b")), 1);

    rig.host.apply(vec![changed]).await;
    assert_eq!(rig.fake("b").stops.load(Ordering::SeqCst), 1);
    let ids: Vec<_> = rig.host.statuses().into_iter().map(|s| s.id).collect();
    assert_eq!(ids, ["a"]);

    rig.host.shutdown().await;
    assert_eq!(a.stops.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn a_failing_start_is_tried_again_with_a_growing_wait() {
    let rig = Rig::new().await;
    let a = rig.fake("a");
    a.fail_starts.store(3, Ordering::SeqCst);
    rig.host.apply(vec![osc("a")]).await;
    assert!(until(|| matches!(rig.phase("a"), Phase::Retrying { ref error, .. } if error.contains("in use"))).await);
    rig.until_running("a").await;
    let status = rig.host.status("a").unwrap();
    assert_eq!(status.restarts, 3);
    assert_eq!(starts(&a), 4);

    // A bridge that ends by itself is started again too.
    a.end();
    assert!(until(|| starts(&a) == 5).await);
    rig.until_running("a").await;
    rig.host.shutdown().await;
}

#[tokio::test]
async fn bad_settings_wait_and_an_off_bridge_does_not_start() {
    let rig = Rig::new().await;
    let mut bad = osc("bad");
    bad.label = Some("bad".into());
    let mut off = osc("off");
    off.enabled = false;
    rig.host.apply(vec![bad, off]).await;
    assert!(until(|| matches!(rig.phase("bad"), Phase::Failed { ref error, .. } if error.contains("interface"))).await);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(rig.host.status("bad").unwrap().restarts, 0);
    assert_eq!(rig.phase("off"), Phase::Off);
    assert_eq!(starts(&rig.fake("off")), 0);
    assert!(!rig.host.restart("off").await);
}

#[tokio::test]
async fn restart_and_stop_end_the_bridge_cleanly_even_while_it_waits() {
    let rig = Rig::new().await;
    rig.host.apply(vec![osc("a")]).await;
    rig.until_running("a").await;
    assert!(rig.host.restart("a").await);
    rig.until_running("a").await;
    let a = rig.fake("a");
    assert_eq!((starts(&a), a.stops.load(Ordering::SeqCst)), (2, 1));

    // Stopping during the wait before a retry is prompt.
    let Rig {
        router: _router,
        fakes,
        host,
    } = Rig::new().await;
    let host = host.with_backoff(Backoff {
        first: Duration::from_secs(30),
        max: Duration::from_secs(30),
        healthy: Duration::from_secs(30),
    });
    fakes
        .lock()
        .entry("a".into())
        .or_default()
        .fail_starts
        .store(1, Ordering::SeqCst);
    host.apply(vec![osc("a")]).await;
    assert!(until(|| matches!(host.status("a").unwrap().phase, Phase::Retrying { .. })).await);
    let began = Instant::now();
    host.apply(vec![]).await;
    assert!(began.elapsed() < Duration::from_secs(1));
    assert!(host.statuses().is_empty());
}
