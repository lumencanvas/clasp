//! ACKs for SET and BUNDLE only for clients that want them.
//!
//! A client whose HELLO lists `noack` gets no ACK for a SET or BUNDLE that
//! succeeds; a refused one still gets its ERROR. Any other client gets an
//! ACK as from a 4.5 router.

use std::time::Duration;

use clasp_core::{
    codec, BundleMessage, GetMessage, HelloMessage, Message, PublishMessage, SetMessage,
    SignalType, Value,
};
use clasp_test_utils::TestRouter;
use clasp_transport::{
    Transport, TransportEvent, TransportReceiver, TransportSender, WebSocketTransport,
};

/// Connect without the client library, list `features` in HELLO, send
/// `messages` and then a GET of `/sync`, and return what arrives up to the
/// GET's reply.
async fn replies_to(router: &TestRouter, features: &[&str], messages: &[Message]) -> Vec<Message> {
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

    for message in messages {
        sender.send(codec::encode(message).unwrap()).await.unwrap();
    }
    // Replies come in order, so the GET's ERROR 201 marks the end of what
    // the message caused.
    let get = Message::Get(GetMessage {
        address: "/sync".to_string(),
        correlation_id: None,
    });
    sender.send(codec::encode(&get).unwrap()).await.unwrap();
    let mut replies = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while let Ok(Some(event)) = tokio::time::timeout_at(deadline, receiver.recv()).await {
        if let TransportEvent::Data(data) = event {
            match codec::decode(&data).unwrap().0 {
                Message::Error(e) if e.address.as_deref() == Some("/sync") => return replies,
                other => replies.push(other),
            }
        }
    }
    panic!("no reply to the GET; before it: {replies:?}");
}

fn set(address: &str, revision: Option<u64>) -> Message {
    Message::Set(SetMessage {
        address: address.to_string(),
        value: Value::Float(1.0),
        revision,
        lock: false,
        unlock: false,
        ttl: None,
    })
}

fn bundle() -> Message {
    Message::Bundle(BundleMessage {
        timestamp: None,
        messages: vec![
            set("/bundle/a", None),
            Message::Publish(PublishMessage {
                address: "/bundle/b".to_string(),
                signal: Some(SignalType::Event),
                value: None,
                payload: Some(Value::Int(1)),
                samples: None,
                rate: None,
                id: None,
                phase: None,
                timestamp: None,
                timeline: None,
            }),
        ],
    })
}

#[tokio::test]
async fn a_client_that_opts_out_gets_no_ack_for_a_set() {
    let router = TestRouter::start().await;
    let replies = replies_to(&router, &["param", "notfound", "noack"], &[set("/a", None)]).await;
    assert!(replies.is_empty(), "got {replies:?}");
}

#[tokio::test]
async fn a_client_that_opts_out_gets_no_ack_for_a_bundle() {
    let router = TestRouter::start().await;
    let replies = replies_to(&router, &["param", "notfound", "noack"], &[bundle()]).await;
    assert!(replies.is_empty(), "got {replies:?}");
}

#[tokio::test]
async fn a_client_that_does_not_opt_out_gets_acks_as_before() {
    let router = TestRouter::start().await;
    let replies = replies_to(&router, &["param", "notfound"], &[set("/a", None)]).await;
    match replies.as_slice() {
        [Message::Ack(ack)] => {
            assert_eq!(ack.address.as_deref(), Some("/a"));
            assert_eq!(ack.revision, Some(1));
        }
        other => panic!("expected one ACK, got {other:?}"),
    }
    let replies = replies_to(&router, &["param", "notfound"], &[bundle()]).await;
    assert!(
        matches!(replies.as_slice(), [Message::Ack(_)]),
        "expected one ACK, got {replies:?}"
    );
}

#[tokio::test]
async fn a_refused_set_still_gets_its_error() {
    let router = TestRouter::start().await;
    // The second SET expects revision 7 of an address at revision 1.
    let replies = replies_to(
        &router,
        &["param", "notfound", "noack"],
        &[set("/a", None), set("/a", Some(7))],
    )
    .await;
    match replies.as_slice() {
        [Message::Error(e)] => assert_eq!(e.address.as_deref(), Some("/a")),
        other => panic!("expected one ERROR, got {other:?}"),
    }
}

#[tokio::test]
async fn a_refused_set_in_a_bundle_gets_its_error() {
    let router = TestRouter::start().await;
    let stale = Message::Bundle(BundleMessage {
        timestamp: None,
        messages: vec![set("/bundle/ok", None), set("/bundle/a", Some(7))],
    });
    let replies = replies_to(
        &router,
        &["param", "notfound", "noack"],
        &[set("/bundle/a", None), stale.clone()],
    )
    .await;
    match replies.as_slice() {
        [Message::Error(e)] => assert_eq!(e.address.as_deref(), Some("/bundle/a")),
        other => panic!("expected one ERROR, got {other:?}"),
    }
    // A client that wants ACKs gets the ERROR and then the bundle's ACK.
    let replies = replies_to(&router, &["param", "notfound"], &[stale]).await;
    assert!(
        matches!(replies.as_slice(), [Message::Error(_), Message::Ack(_)]),
        "got {replies:?}"
    );
}
