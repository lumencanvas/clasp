use super::*;
use bytes::Bytes;
use clasp_core::{PublishMessage, SetMessage, SubscribeOptions, Value};
use std::sync::atomic::Ordering;
use tokio::sync::mpsc;

/// A bus that is not local, so the router treats it as a real cross-pod
/// bus. The tests feed the inbound channel by hand.
struct ActiveBus;

#[async_trait::async_trait]
impl clasp_bus::SignalBus for ActiveBus {
    async fn publish(&self, _subject: &str, _payload: Bytes) -> clasp_bus::BusResult<()> {
        Ok(())
    }
    async fn subscribe(&self, _subject: &str) -> clasp_bus::BusResult<()> {
        Ok(())
    }
    async fn unsubscribe(&self, _subject: &str) -> clasp_bus::BusResult<()> {
        Ok(())
    }
    fn is_local(&self) -> bool {
        false
    }
}

/// A connection whose transport panics on every send, standing in for any
/// bug on the delivery path of one signal.
struct PanickingSender;

#[async_trait::async_trait]
impl TransportSender for PanickingSender {
    async fn send(&self, _data: Bytes) -> clasp_transport::Result<()> {
        panic!("injected delivery panic");
    }
    fn try_send(&self, _data: Bytes) -> clasp_transport::Result<()> {
        panic!("injected delivery panic");
    }
    fn is_connected(&self) -> bool {
        true
    }
    async fn close(&self) -> clasp_transport::Result<()> {
        Ok(())
    }
}

async fn free_port() -> u16 {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    listener.local_addr().unwrap().port()
}

async fn eventually(check: impl Fn() -> bool) -> bool {
    let start = std::time::Instant::now();
    while start.elapsed() < Duration::from_secs(3) {
        if check() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    check()
}

/// Serve `router` on a loopback WebSocket port and wait until its
/// background tasks (the inbound task among them) have been started.
async fn serve(router: &Arc<Router>) -> tokio::task::JoinHandle<()> {
    let addr = format!("127.0.0.1:{}", free_port().await);
    let handle = {
        let router = Arc::clone(router);
        tokio::spawn(async move {
            let _ = router.serve_websocket(&addr).await;
        })
    };
    assert!(
        eventually(|| router.background.started.load(Ordering::SeqCst)).await,
        "router did not start serving"
    );
    handle
}

async fn stop(router: &Arc<Router>, handle: tokio::task::JoinHandle<()>) {
    router.stop();
    let _ = tokio::time::timeout(Duration::from_secs(2), handle).await;
}

fn signal(msg: Message) -> clasp_bus::InboundSignal {
    clasp_bus::InboundSignal {
        subject: "clasp.test".to_string(),
        origin: "pod-remote".to_string(),
        payload: codec::encode(&msg).unwrap().to_vec(),
    }
}

fn remote_set(address: &str, value: i64, revision: u64) -> clasp_bus::InboundSignal {
    signal(Message::Set(SetMessage {
        address: address.to_string(),
        value: Value::Int(value),
        revision: Some(revision),
        lock: false,
        unlock: false,
        ttl: None,
    }))
}

fn remote_event(address: &str) -> clasp_bus::InboundSignal {
    signal(Message::Publish(PublishMessage {
        address: address.to_string(),
        signal: Some(SignalType::Event),
        value: Some(Value::Int(1)),
        payload: None,
        samples: None,
        rate: None,
        id: None,
        phase: None,
        timestamp: None,
        timeline: None,
    }))
}

/// `with_signal_bus` used to spawn the inbound task on the spot, holding a
/// clone of the state the router had at that moment. `with_journal` then
/// found the state shared and replaced it, so remote SETs were applied to
/// a state nothing served.
#[cfg(feature = "journal")]
#[tokio::test]
async fn inbound_set_lands_in_served_state_when_bus_is_wired_before_journal() {
    let (tx, rx) = mpsc::channel(8);
    let router = Arc::new(
        Router::default()
            .with_signal_bus(Arc::new(ActiveBus), rx)
            .with_journal(Arc::new(clasp_journal::MemoryJournal::new(64))),
    );
    assert!(
        router.state().journal().is_some(),
        "the served state carries the journal"
    );
    let handle = serve(&router).await;

    tx.send(remote_set("/state/x", 42, 1)).await.unwrap();

    assert!(
        eventually(|| router.state().get("/state/x") == Some(Value::Int(42))).await,
        "the remote SET never reached the state the router serves"
    );

    stop(&router, handle).await;
}

/// The signal bus builder only stores the bus and its receiver. It starts
/// nothing, so it needs no runtime and cannot capture state that a later
/// builder replaces.
#[test]
fn with_signal_bus_starts_nothing_and_needs_no_runtime() {
    let (_tx, rx) = mpsc::channel(8);
    let router = Router::default().with_signal_bus(Arc::new(ActiveBus), rx);
    assert_eq!(router.background.alive.load(Ordering::SeqCst), 0);
    assert_eq!(
        Arc::strong_count(&router.state),
        1,
        "no task may hold the state before the router is served"
    );
}

/// One signal whose delivery panics used to kill the inbound task, after
/// which the pod received nothing from the bus until restart.
#[tokio::test]
async fn panic_while_delivering_one_signal_does_not_deafen_the_pod() {
    let (tx, rx) = mpsc::channel(8);
    let router = Arc::new(Router::default().with_signal_bus(Arc::new(ActiveBus), rx));

    // A local subscriber to /boom/** whose transport panics on send.
    router.subscriptions.add(
        crate::subscription::Subscription::new(
            1,
            "s-panic".to_string(),
            "/boom/**",
            vec![],
            SubscribeOptions::default(),
        )
        .unwrap(),
    );
    router.sessions.insert(
        "s-panic".to_string(),
        Arc::new(Session::new(
            Arc::new(PanickingSender),
            "panicker".to_string(),
            vec![],
        )),
    );

    let handle = serve(&router).await;

    tx.send(remote_event("/boom/1")).await.unwrap();
    tx.send(remote_set("/state/after", 7, 1)).await.unwrap();

    assert!(
        eventually(|| router.state().get("/state/after") == Some(Value::Int(7))).await,
        "the pod stopped processing bus signals after one delivery panicked"
    );

    // It keeps surviving panics and keeps delivering.
    tx.send(remote_event("/boom/2")).await.unwrap();
    tx.send(remote_set("/state/after", 8, 2)).await.unwrap();
    assert!(eventually(|| router.state().get("/state/after") == Some(Value::Int(8))).await);

    stop(&router, handle).await;
}

/// The inbound task follows the serve lifecycle like the other background
/// tasks: it ends on stop() and a later serve starts it again on the same
/// receiver.
#[tokio::test]
async fn inbound_task_resumes_when_the_router_is_served_again() {
    let (tx, rx) = mpsc::channel(8);
    let router = Arc::new(Router::default().with_signal_bus(Arc::new(ActiveBus), rx));

    let handle = serve(&router).await;
    tx.send(remote_set("/state/x", 1, 1)).await.unwrap();
    assert!(eventually(|| router.state().get("/state/x") == Some(Value::Int(1))).await);

    stop(&router, handle).await;
    assert!(
        eventually(|| router.background.alive.load(Ordering::SeqCst) == 0).await,
        "background tasks should end on stop()"
    );
    assert!(!tx.is_closed(), "the receiver survives stop()");

    let handle = serve(&router).await;
    tx.send(remote_set("/state/x", 2, 2)).await.unwrap();
    assert!(
        eventually(|| router.state().get("/state/x") == Some(Value::Int(2))).await,
        "the pod stayed deaf to the bus after being served again"
    );

    stop(&router, handle).await;
}

/// The inbound task and the reconnect watch are start-once background
/// tasks: several transports serving one router share a single pair.
#[tokio::test]
async fn concurrent_serves_start_one_inbound_task() {
    let (_tx, rx) = mpsc::channel::<clasp_bus::InboundSignal>(8);
    let plain = Arc::new(Router::default());
    let bused = Arc::new(Router::default().with_signal_bus(Arc::new(ActiveBus), rx));

    let mut handles = Vec::new();
    for router in [&plain, &plain, &bused, &bused] {
        handles.push(serve(router).await);
    }
    tokio::time::sleep(Duration::from_millis(200)).await;

    let alive = |r: &Arc<Router>| r.background.alive.load(Ordering::SeqCst);
    assert_eq!(
        alive(&bused),
        alive(&plain) + 2,
        "a signal bus adds exactly two background tasks"
    );

    plain.stop();
    bused.stop();
    for handle in handles {
        let _ = tokio::time::timeout(Duration::from_secs(2), handle).await;
    }
}
