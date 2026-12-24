//! What a new session is sent after WELCOME: every param it may read (the
//! default), or with `WelcomeSnapshot::Empty` an empty SNAPSHOT, its params
//! then coming through its subscriptions.

use std::time::Duration;

use clasp_client::Clasp;
use clasp_core::{codec, HelloMessage, Message, SubscribeMessage};
use clasp_router::{Router, RouterConfig, WelcomeSnapshot};
use clasp_test_utils::TestRouter;
use clasp_transport::{
    Transport, TransportEvent, TransportReceiver, TransportSender, WebSocketTransport,
};

/// Connect without the client library; return the addresses in each
/// SNAPSHOT received within `wait`, after sending `then`.
async fn snapshots(url: &str, then: Option<Message>, wait: Duration) -> Vec<Vec<String>> {
    let (sender, mut receiver) = WebSocketTransport::connect(url).await.unwrap();
    let hello = Message::Hello(HelloMessage {
        version: 2,
        name: "raw".to_string(),
        features: vec!["param".to_string()],
        capabilities: None,
        token: None,
    });
    sender.send(codec::encode(&hello).unwrap()).await.unwrap();
    if let Some(message) = then {
        sender.send(codec::encode(&message).unwrap()).await.unwrap();
    }
    let mut got = Vec::new();
    let deadline = tokio::time::Instant::now() + wait;
    while let Ok(Some(event)) = tokio::time::timeout_at(deadline, receiver.recv()).await {
        if let TransportEvent::Data(data) = event {
            if let Message::Snapshot(s) = codec::decode(&data).unwrap().0 {
                got.push(s.params.into_iter().map(|p| p.address).collect());
            }
        }
    }
    got
}

async fn router_with(policy: Option<WelcomeSnapshot>) -> TestRouter {
    let mut router = Router::new(RouterConfig::default());
    if let Some(policy) = policy {
        router = router.with_welcome_snapshot(policy);
    }
    let router = TestRouter::start_with_router(router).await;
    let writer = Clasp::connect_to(&router.url()).await.unwrap();
    writer.set("/welcome/a", 1).await.unwrap();
    writer.set("/other/b", 2).await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    router
}

#[tokio::test]
async fn by_default_the_welcome_snapshot_holds_every_param() {
    let router = router_with(None).await;
    let mut got = snapshots(&router.url(), None, Duration::from_millis(300)).await;
    got.iter_mut().for_each(|s| s.sort());
    assert_eq!(
        got,
        vec![vec!["/other/b".to_string(), "/welcome/a".to_string()]]
    );
}

#[tokio::test]
async fn an_empty_welcome_snapshot_leaves_params_to_subscriptions() {
    let router = router_with(Some(WelcomeSnapshot::Empty)).await;
    let subscribe = Message::Subscribe(SubscribeMessage {
        id: 1,
        pattern: "/welcome/**".to_string(),
        types: vec![],
        options: None,
    });
    let got = snapshots(&router.url(), Some(subscribe), Duration::from_millis(300)).await;
    assert_eq!(got, vec![vec![], vec!["/welcome/a".to_string()]]);
}
