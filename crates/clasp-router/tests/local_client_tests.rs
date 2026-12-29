//! A client in the router's own process, connected without a socket: what
//! a relay uses for the bridges it hosts.

use clasp_client::{Clasp, Dialer};
use clasp_core::Value;
use clasp_router::Router;
use clasp_test_utils::TestRouter;
use std::sync::Arc;
use std::time::Duration;

fn local(router: &Arc<Router>) -> Dialer {
    let router = Arc::clone(router);
    Dialer::new(move || {
        let opened = router.connect_local();
        async move { opened }
    })
}

async fn until(what: &str, mut done: impl FnMut() -> bool) {
    let started = std::time::Instant::now();
    while !done() {
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "timed out: {what}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn a_local_client_and_a_websocket_client_see_each_other() {
    let router = Arc::new(Router::default());
    let served = TestRouter::start_with_shared_router(Arc::clone(&router)).await;

    let bridge = Clasp::builder("local")
        .name("bridge")
        .dialer(local(&router))
        .connect()
        .await
        .expect("the local client connects");
    let app = Clasp::connect_to(&served.url()).await.unwrap();

    let seen = Arc::new(parking_lot::Mutex::new(Vec::new()));
    let into = Arc::clone(&seen);
    app.subscribe("/osc/**", move |value, address| {
        into.lock().push((address.to_string(), value));
    })
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;

    bridge.set("/osc/fader", 0.25).await.unwrap();
    until("the app sees the bridge's write", || {
        !seen.lock().is_empty()
    })
    .await;
    assert_eq!(
        seen.lock()[0],
        ("/osc/fader".to_string(), Value::Float(0.25))
    );

    // The app's write is on another connection, so ask until it lands.
    app.set("/osc/fader", 0.75).await.unwrap();
    let started = std::time::Instant::now();
    while bridge.get("/osc/fader").await.unwrap() != Value::Float(0.75) {
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "the bridge never saw the app's write"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn a_dropped_local_client_reconnects_by_dialing_again() {
    let router = Arc::new(Router::default());
    let _served = TestRouter::start_with_shared_router(Arc::clone(&router)).await;

    let bridge = Arc::new(
        Clasp::builder("local")
            .name("bridge")
            .reconnect_interval(50)
            .dialer(local(&router))
            .connect()
            .await
            .unwrap(),
    );
    bridge.start_reconnect_loop();
    let first = bridge.session_id().unwrap();

    assert!(router.admin().disconnect(&first, "test").await);
    until("a new session", || {
        bridge.is_connected() && bridge.session_id().is_some_and(|id| id != first)
    })
    .await;
    bridge.set("/osc/after", 1).await.unwrap();
    assert_eq!(bridge.get("/osc/after").await.unwrap(), Value::Int(1));
}
