//! GET on an address with no value.
//!
//! A client whose HELLO lists `notfound` gets ERROR 201 with the address; any
//! other client gets no reply, as from a 4.5 router, so no existing client
//! sees an ERROR it does not expect.

use std::time::Duration;

use clasp_client::Clasp;
use clasp_core::{codec, GetMessage, HelloMessage, Message, Value};
use clasp_test_utils::TestRouter;
use clasp_transport::{
    Transport, TransportEvent, TransportReceiver, TransportSender, WebSocketTransport,
};

/// Connect without the client library, list `features` in HELLO, send a GET
/// for `address`, and return what arrives in the next 500 ms.
async fn raw_get(router: &TestRouter, features: &[&str], address: &str) -> Vec<Message> {
    let (sender, mut receiver) = WebSocketTransport::connect(&router.url()).await.unwrap();
    let hello = Message::Hello(HelloMessage {
        version: 2,
        name: "raw".to_string(),
        features: features.iter().map(|f| f.to_string()).collect(),
        capabilities: None,
        token: None,
    });
    sender.send(codec::encode(&hello).unwrap()).await.unwrap();
    // WELCOME, then the initial snapshot.
    let mut seen = 0;
    while seen < 2 {
        if let Some(TransportEvent::Data(data)) = receiver.recv().await {
            match codec::decode(&data).unwrap().0 {
                Message::Welcome(_) | Message::Snapshot(_) => seen += 1,
                _ => {}
            }
        }
    }

    let get = Message::Get(GetMessage {
        address: address.to_string(),
        correlation_id: None,
    });
    sender.send(codec::encode(&get).unwrap()).await.unwrap();
    let mut replies = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_millis(500);
    while let Ok(Some(event)) = tokio::time::timeout_at(deadline, receiver.recv()).await {
        if let TransportEvent::Data(data) = event {
            replies.push(codec::decode(&data).unwrap().0);
        }
    }
    replies
}

#[tokio::test]
async fn a_client_that_asks_gets_error_201_for_a_get_miss() {
    let router = TestRouter::start().await;
    let replies = raw_get(&router, &["param", "notfound"], "/nothing/here").await;
    match replies.as_slice() {
        [Message::Error(e)] => {
            assert_eq!(e.code, 201);
            assert_eq!(e.address.as_deref(), Some("/nothing/here"));
        }
        other => panic!("expected one ERROR 201, got {other:?}"),
    }
}

#[tokio::test]
async fn a_client_that_does_not_ask_gets_no_reply_as_before() {
    let router = TestRouter::start().await;
    let replies = raw_get(&router, &["param"], "/nothing/here").await;
    assert!(replies.is_empty(), "a 4.5 client got {replies:?}");
}

#[tokio::test]
async fn a_get_hit_is_a_snapshot_whatever_the_features() {
    let router = TestRouter::start().await;
    let writer = Clasp::connect_to(&router.url()).await.unwrap();
    writer.set("/here/value", 3.0).await.unwrap();
    // Wait until the router holds it, through a client with an empty cache.
    let reader = Clasp::connect_to(&router.url()).await.unwrap();
    let stored = clasp_test_utils::wait_for(
        || async { matches!(reader.get_optional("/here/value").await, Ok(Some(_))) },
        Duration::from_millis(20),
        Duration::from_secs(2),
    )
    .await;
    assert!(stored, "the SET never reached the router");
    reader.close().await;

    let replies = raw_get(&router, &["param", "notfound"], "/here/value").await;
    match replies.as_slice() {
        [Message::Snapshot(s)] => {
            assert_eq!(s.params.len(), 1);
            assert_eq!(s.params[0].value, Value::Float(3.0));
        }
        other => panic!("expected one SNAPSHOT, got {other:?}"),
    }
    writer.close().await;
}

/// The client library asks, so a GET miss fails at once instead of after
/// the 5 s timeout, and `get_optional` reports it as `None`.
#[tokio::test]
async fn the_client_fails_a_get_miss_at_once() {
    let router = TestRouter::start().await;
    let client = Clasp::connect_to(&router.url()).await.unwrap();

    let started = std::time::Instant::now();
    let err = client.get("/nothing/here").await.unwrap_err();
    assert!(
        err.to_string().contains("no value at /nothing/here"),
        "{err}"
    );
    assert_eq!(client.get_optional("/nothing/here").await.unwrap(), None);
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "{:?}",
        started.elapsed()
    );
    assert!(client.last_error().is_none(), "a miss is not an error");

    client.set("/nothing/here", 1.0).await.unwrap();
    let value = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if let Some(v) = client.get_optional("/nothing/here").await.unwrap() {
                return v;
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(value, Value::Float(1.0));
    client.close().await;
}
