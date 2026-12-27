//! A client in the router's process: a session like any other.

use super::*;
use clasp_core::{codec, HelloMessage, Message, SetMessage, Value, PROTOCOL_VERSION};
use clasp_transport::{TransportEvent, TransportReceiver, TransportSender};
use std::time::Duration;

async fn next_message(rx: &mut clasp_transport::ChannelReceiver) -> Message {
    loop {
        match tokio::time::timeout(Duration::from_secs(2), rx.recv()).await {
            Ok(Some(TransportEvent::Data(data))) => return codec::decode(&data).unwrap().0,
            Ok(Some(_)) => continue,
            other => panic!("no message: {other:?}"),
        }
    }
}

async fn send(tx: &clasp_transport::ChannelSender, message: &Message) {
    tx.send(codec::encode(message).unwrap())
        .await
        .unwrap();
}

#[tokio::test]
async fn a_local_client_says_hello_and_writes_like_any_other() {
    let router = Router::default();
    assert!(
        router.connect_local().is_err(),
        "nothing connects before the router serves"
    );
    *router.running.write() = true;

    let (tx, mut rx) = router.connect_local().unwrap();
    send(
        &tx,
        &Message::Hello(HelloMessage {
            version: PROTOCOL_VERSION,
            name: "bridge osc".into(),
            features: vec!["param".into()],
            capabilities: None,
            token: None,
        }),
    )
    .await;
    assert!(matches!(next_message(&mut rx).await, Message::Welcome(_)));
    send(
        &tx,
        &Message::Set(SetMessage {
            address: "/osc/fader".into(),
            value: Value::Float(0.5),
            revision: None,
            lock: false,
            unlock: false,
            ttl: None,
        }),
    )
    .await;

    let started = std::time::Instant::now();
    while router.state().get("/osc/fader").is_none() && started.elapsed() < Duration::from_secs(2) {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(router.state().get("/osc/fader"), Some(Value::Float(0.5)));
    let peer = router
        .admin()
        .sessions()
        .into_iter()
        .find(|s| s.name == "bridge osc")
        .expect("the session is listed");
    assert_eq!(peer.peer.map(|p| p.transport), Some("local"));

    drop(tx);
    let started = std::time::Instant::now();
    while router.session_count() > 0 && started.elapsed() < Duration::from_secs(2) {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        router.session_count(),
        0,
        "closing the end ends the session"
    );
}
