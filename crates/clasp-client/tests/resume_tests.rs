//! Resumable subscriptions against a router with an event log: the client
//! keeps a cursor, resubscribes with it after a reconnect, and gets the
//! events it missed exactly once.

use clasp_client::{Clasp, ClaspBuilder};
use clasp_core::Value;
use clasp_router::{EventLog, ReplayConfig, Router, RouterConfig};
use clasp_test_utils::{find_available_port, wait_for, TestRouter, ValueCollector};
use parking_lot::Mutex;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;

const WAIT: Duration = Duration::from_secs(10);

/// A TCP forwarder in front of the router that can be cut and restored on
/// the same port, so a client loses its connection without the router
/// going away.
struct Proxy {
    port: u16,
    target: u16,
    tasks: Arc<Mutex<Vec<JoinHandle<()>>>>,
}

impl Proxy {
    async fn start(target: u16) -> Self {
        let proxy = Self {
            port: find_available_port().await,
            target,
            tasks: Arc::new(Mutex::new(Vec::new())),
        };
        proxy.restore().await;
        proxy
    }

    fn url(&self) -> String {
        format!("ws://127.0.0.1:{}", self.port)
    }

    /// Close the listener and every forwarded connection.
    fn cut(&self) {
        for task in self.tasks.lock().drain(..) {
            task.abort();
        }
    }

    async fn restore(&self) {
        let listener = TcpListener::bind(("127.0.0.1", self.port)).await.unwrap();
        let target = self.target;
        let tasks = Arc::clone(&self.tasks);
        let accept = tokio::spawn(async move {
            while let Ok((mut inbound, _)) = listener.accept().await {
                let forward = tokio::spawn(async move {
                    if let Ok(mut outbound) = TcpStream::connect(("127.0.0.1", target)).await {
                        let _ = tokio::io::copy_bidirectional(&mut inbound, &mut outbound).await;
                    }
                });
                tasks.lock().push(forward);
            }
        });
        self.tasks.lock().push(accept);
    }
}

fn replay_router(patterns: &[&str]) -> (Arc<Router>, Arc<EventLog>) {
    let log = Arc::new(
        EventLog::new(ReplayConfig {
            patterns: patterns.iter().map(|p| p.to_string()).collect(),
            ..Default::default()
        })
        .unwrap(),
    );
    let router = Router::new(RouterConfig {
        rate_limit_burst: 0,
        rate_limiting_enabled: false,
        ..Default::default()
    })
    .with_event_log(Arc::clone(&log));
    (Arc::new(router), log)
}

async fn until(check: impl Fn() -> bool) -> bool {
    let check = &check;
    wait_for(|| async move { check() }, Duration::from_millis(10), WAIT).await
}

fn addresses(collector: &ValueCollector) -> Vec<String> {
    collector.values().into_iter().map(|(a, _)| a).collect()
}

/// The phase 5 gate through the client: events published while the
/// subscriber's connection is down arrive after it reconnects, once each,
/// in order.
#[tokio::test]
async fn a_reconnecting_client_gets_the_events_it_missed() {
    let (router, log) = replay_router(&["/chat/**"]);
    let server = TestRouter::start_with_shared_router(Arc::clone(&router)).await;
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
    let id = client
        .subscribe_resumable("/chat/**", None, collector.callback_ref())
        .await
        .unwrap();
    assert!(until(|| client.cursor(id).is_some()).await, "catch-up ACK");

    let writer = server.connect_client().await.unwrap();
    writer.emit("/chat/1", Value::Int(1)).await.unwrap();
    assert!(collector.wait_for_count(1, WAIT).await);

    proxy.cut();
    assert!(until(|| !client.is_connected()).await);
    let before = log.last_seq();
    writer.emit("/chat/2", Value::Int(2)).await.unwrap();
    writer.emit("/lights/1", Value::Int(0)).await.unwrap();
    writer.emit("/chat/3", Value::Int(3)).await.unwrap();
    assert!(until(|| log.last_seq() == before + 2).await);

    proxy.restore().await;
    assert!(collector.wait_for_count(3, WAIT).await, "the missed events");
    assert!(until(|| client.cursor(id) == Some(log.last_seq())).await);

    writer.emit("/chat/4", Value::Int(4)).await.unwrap();
    assert!(collector.wait_for_count(4, WAIT).await);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(
        addresses(&collector),
        vec!["/chat/1", "/chat/2", "/chat/3", "/chat/4"],
        "each event once, in order"
    );
    assert!(client.last_error().is_none(), "no expired cursor");

    client.close().await;
    writer.close().await;
}

/// A cursor saved by an earlier run picks up where it left off.
#[tokio::test]
async fn a_saved_cursor_resumes_in_a_new_client() {
    let (router, log) = replay_router(&["/chat/**"]);
    let server = TestRouter::start_with_shared_router(router).await;
    let writer = server.connect_client().await.unwrap();
    // Sequences start from the clock, not from zero.
    let base = log.last_seq();
    writer.emit("/chat/1", Value::Int(1)).await.unwrap();
    assert!(until(|| log.last_seq() == base + 1).await);
    let saved = base + 1;
    writer.emit("/chat/2", Value::Int(2)).await.unwrap();
    writer.emit("/chat/3", Value::Int(3)).await.unwrap();
    assert!(until(|| log.last_seq() == saved + 2).await);

    let client: Clasp = server.connect_client().await.unwrap();
    let collector = ValueCollector::new();
    let id = client
        .subscribe_resumable("/chat/**", Some(saved), collector.callback_ref())
        .await
        .unwrap();
    assert!(collector.wait_for_count(2, WAIT).await);
    assert_eq!(addresses(&collector), vec!["/chat/2", "/chat/3"]);
    assert!(until(|| client.cursor(id) == Some(saved + 2)).await);

    client.close().await;
    writer.close().await;
}

/// On a router without an event log a resumable subscription still gets
/// events, as plain deliveries, and has no position to report.
#[tokio::test]
async fn without_an_event_log_a_resumable_subscription_is_plain() {
    let server = TestRouter::start().await;
    let client = server.connect_client().await.unwrap();
    let collector = ValueCollector::new();
    let id = client
        .subscribe_resumable("/chat/**", None, collector.callback_ref())
        .await
        .unwrap();
    // A GET round trip orders the subscribe before the publish below.
    client.set("/sync", Value::Int(0)).await.unwrap();
    let _ = client.get("/sync").await;

    let writer = server.connect_client().await.unwrap();
    writer.emit("/chat/1", Value::Int(1)).await.unwrap();
    assert!(collector.wait_for_count(1, WAIT).await);
    assert_eq!(client.cursor(id), None);

    client.close().await;
    writer.close().await;
}
