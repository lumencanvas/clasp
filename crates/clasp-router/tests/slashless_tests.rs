//! Clients that leave the leading `/` off addresses, as 3.x and 4.x apps
//! did against a 4.x router: the router adds it to what they send and gives
//! them back the spelling they used, so they work with slashed clients.

use std::time::Duration;

use clasp_client::Clasp;
use clasp_core::{
    codec, GetMessage, HelloMessage, Message, SetMessage, SubscribeMessage, UnsubscribeMessage,
    Value,
};
use clasp_test_utils::TestRouter;
use clasp_transport::{
    Transport, TransportEvent, TransportReceiver, TransportSender, WebSocketTransport,
};

/// A client without the client library, which sends what it is given.
struct Raw {
    sender: <WebSocketTransport as Transport>::Sender,
    receiver: <WebSocketTransport as Transport>::Receiver,
}

impl Raw {
    async fn connect(router: &TestRouter) -> Self {
        let (sender, mut receiver) = WebSocketTransport::connect(&router.url()).await.unwrap();
        let hello = Message::Hello(HelloMessage {
            version: 2,
            name: "old app".to_string(),
            features: vec!["param".to_string(), "event".to_string()],
            capabilities: None,
            token: None,
        });
        sender.send(codec::encode(&hello).unwrap()).await.unwrap();
        // WELCOME, then the initial snapshot.
        let mut seen = 0;
        while seen < 2 {
            if let Some(TransportEvent::Data(data)) = receiver.recv().await {
                match codec::decode_without_limits(&data).unwrap().0 {
                    Message::Welcome(_) | Message::Snapshot(_) => seen += 1,
                    _ => {}
                }
            }
        }
        Self { sender, receiver }
    }

    async fn send(&self, message: Message) {
        self.sender
            .send(codec::encode(&message).unwrap())
            .await
            .unwrap();
    }

    async fn subscribe(&self, id: u32, pattern: &str) {
        self.send(Message::Subscribe(SubscribeMessage {
            id,
            pattern: pattern.to_string(),
            types: vec![],
            options: None,
        }))
        .await;
    }

    async fn set(&self, address: &str, value: i64) {
        self.send(Message::Set(SetMessage {
            address: address.to_string(),
            value: Value::Int(value),
            revision: None,
            lock: false,
            unlock: false,
            ttl: None,
        }))
        .await;
    }

    /// The addresses of the SETs, SNAPSHOT params and ERRORs that arrive in
    /// the next 400 ms, with their values (`-1` for an ERROR).
    async fn received(&mut self) -> Vec<(String, i64)> {
        let mut seen = Vec::new();
        let deadline = tokio::time::Instant::now() + Duration::from_millis(400);
        while let Ok(Some(event)) = tokio::time::timeout_at(deadline, self.receiver.recv()).await {
            let TransportEvent::Data(data) = event else {
                continue;
            };
            match codec::decode_without_limits(&data).unwrap().0 {
                Message::Set(set) => seen.push((set.address, int(&set.value))),
                Message::Snapshot(snapshot) => {
                    for param in snapshot.params {
                        seen.push((param.address, int(&param.value)));
                    }
                }
                Message::Error(error) => seen.push((error.address.unwrap_or_default(), -1)),
                _ => {}
            }
        }
        seen
    }
}

fn int(value: &Value) -> i64 {
    match value {
        Value::Int(i) => *i,
        Value::Float(f) => *f as i64,
        _ => i64::MIN,
    }
}

fn at(address: &str, value: i64) -> (String, i64) {
    (address.to_string(), value)
}

#[tokio::test]
async fn a_bare_subscription_gets_a_slashed_write_without_the_slash() {
    let router = TestRouter::start().await;
    let mut old = Raw::connect(&router).await;
    old.subscribe(1, "room/**").await;
    assert_eq!(old.received().await, vec![]);

    let new = Clasp::connect_to(&router.url()).await.unwrap();
    new.set("/room/a", 5).await.unwrap();
    assert_eq!(old.received().await, vec![at("room/a", 5)]);
    new.close().await;
}

#[tokio::test]
async fn a_bare_write_reaches_a_slashed_subscription_with_the_slash() {
    let router = TestRouter::start().await;
    let old = Raw::connect(&router).await;
    let new = Clasp::connect_to(&router.url()).await.unwrap();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    new.subscribe("/room/**", move |value, address| {
        let _ = tx.send((address.to_string(), value.as_i64().unwrap_or(i64::MIN)));
    })
    .await
    .unwrap();

    old.set("room/b", 7).await;
    let got = tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .expect("delivered")
        .unwrap();
    assert_eq!(got, at("/room/b", 7));
    assert_eq!(new.get("/room/b").await.unwrap(), Value::Int(7));
    new.close().await;
}

/// The Rust client sends what the app gives it and takes the bare
/// spelling back.
#[tokio::test]
async fn the_rust_client_can_leave_the_slash_off() {
    let router = TestRouter::start().await;
    let old = Clasp::connect_to(&router.url()).await.unwrap();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    old.subscribe("room/**", move |value, address| {
        let _ = tx.send((address.to_string(), value.as_i64().unwrap_or(i64::MIN)));
    })
    .await
    .unwrap();
    let new = Clasp::connect_to(&router.url()).await.unwrap();
    new.set("/room/g", 4).await.unwrap();
    let got = tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .expect("delivered")
        .unwrap();
    assert_eq!(got, at("room/g", 4));
    assert_eq!(old.get("room/g").await.unwrap(), Value::Int(4));
    old.close().await;
    new.close().await;
}

#[tokio::test]
async fn a_bare_get_is_answered_with_the_bare_address() {
    let router = TestRouter::start().await;
    let mut old = Raw::connect(&router).await;
    old.set("room/c", 9).await;
    old.send(Message::Get(GetMessage {
        address: "room/c".to_string(),
        correlation_id: None,
    }))
    .await;
    assert_eq!(old.received().await, vec![at("room/c", 9)]);
}

#[tokio::test]
async fn both_spellings_of_one_session_each_get_the_write() {
    let router = TestRouter::start().await;
    let mut old = Raw::connect(&router).await;
    old.subscribe(1, "room/**").await;
    old.subscribe(2, "/room/d").await;
    let _ = old.received().await;

    old.set("/room/d", 1).await;
    old.set("room/e", 2).await;
    assert_eq!(
        old.received().await,
        vec![at("room/d", 1), at("/room/d", 1), at("room/e", 2)]
    );

    old.send(Message::Unsubscribe(UnsubscribeMessage { id: 1 }))
        .await;
    old.set("/room/d", 3).await;
    assert_eq!(old.received().await, vec![at("/room/d", 3)]);
}

/// An empty segment, as an app builds from an empty field, is taken as 4.5
/// took it, with or without the slash.
#[tokio::test]
async fn an_empty_segment_is_taken_as_in_4_5() {
    let router = TestRouter::start().await;
    let mut old = Raw::connect(&router).await;
    old.subscribe(1, "room/**").await;
    let _ = old.received().await;
    old.set("room//f", 1).await;
    old.set("/room//g", 2).await;
    assert_eq!(
        old.received().await,
        vec![at("room//f", 1), at("room//g", 2)]
    );
}
