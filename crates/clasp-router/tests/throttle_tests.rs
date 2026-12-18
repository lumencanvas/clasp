//! The `max_rate` and `epsilon` subscription options, through a router.

use std::time::Duration;

use clasp_client::Clasp;
use clasp_core::{codec, HelloMessage, Message, SubscribeMessage, SubscribeOptions};
use clasp_test_utils::TestRouter;
use clasp_transport::{
    Transport, TransportEvent, TransportReceiver, TransportSender, WebSocketTransport,
};

/// A subscriber without the client library, so it can set any option.
async fn subscriber(
    router: &TestRouter,
    pattern: &str,
    options: SubscribeOptions,
) -> (impl TransportSender, impl TransportReceiver) {
    let (sender, mut receiver) = WebSocketTransport::connect(&router.url()).await.unwrap();
    let hello = Message::Hello(HelloMessage {
        version: 2,
        name: "raw".to_string(),
        features: vec!["param".to_string(), "noack".to_string()],
        capabilities: None,
        token: None,
    });
    sender.send(codec::encode(&hello).unwrap()).await.unwrap();
    let mut seen = 0;
    while seen < 2 {
        if let Some(TransportEvent::Data(data)) = receiver.recv().await {
            if let Message::Welcome(_) | Message::Snapshot(_) = codec::decode(&data).unwrap().0 {
                seen += 1;
            }
        }
    }
    let subscribe = Message::Subscribe(SubscribeMessage {
        id: 1,
        pattern: pattern.to_string(),
        types: Vec::new(),
        options: Some(options),
    });
    sender
        .send(codec::encode(&subscribe).unwrap())
        .await
        .unwrap();
    (sender, receiver)
}

/// The values of `address` that arrive within `wait`.
async fn values(receiver: &mut impl TransportReceiver, address: &str, wait: Duration) -> Vec<f64> {
    let mut values = Vec::new();
    let deadline = tokio::time::Instant::now() + wait;
    while let Ok(Some(event)) = tokio::time::timeout_at(deadline, receiver.recv()).await {
        let TransportEvent::Data(data) = event else {
            continue;
        };
        let messages = match codec::decode(&data).unwrap().0 {
            Message::Set(set) => vec![(set.address, set.value)],
            Message::Snapshot(snapshot) => snapshot
                .params
                .into_iter()
                .map(|p| (p.address, p.value))
                .collect(),
            _ => Vec::new(),
        };
        for (at, value) in messages {
            if at == address {
                values.push(value.as_f64().unwrap());
            }
        }
    }
    values
}

#[tokio::test]
async fn max_rate_thins_updates_and_ends_on_the_latest() {
    let router = TestRouter::start().await;
    let options = SubscribeOptions {
        max_rate: Some(5),
        ..Default::default()
    };
    let (_sender, mut receiver) = subscriber(&router, "/fader/**", options).await;
    tokio::time::sleep(Duration::from_millis(100)).await;

    // 100 updates in about half a second.
    let writer = Clasp::connect_to(&router.url()).await.unwrap();
    let started = std::time::Instant::now();
    for i in 0..100 {
        writer.set("/fader/1", f64::from(i)).await.unwrap();
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    // Windows sleeps in 15.6 ms ticks, so the loop can take three times as
    // long there: the bound follows the time it took.
    let writing = started.elapsed().as_secs_f64();
    let got = values(&mut receiver, "/fader/1", Duration::from_millis(800)).await;
    assert_eq!(got.first(), Some(&0.0), "the first update goes out at once");
    assert_eq!(got.last(), Some(&99.0), "the held update goes out last");
    // 5 per second over the time the updates took, plus the first and the
    // held one.
    let most = (writing * 5.0).ceil() as usize + 2;
    assert!(
        got.len() <= most,
        "{} updates in {writing:.2} s: {got:?}",
        got.len()
    );
    assert!(got.windows(2).all(|w| w[0] < w[1]), "in order: {got:?}");
}

#[tokio::test]
async fn epsilon_skips_small_changes() {
    let router = TestRouter::start().await;
    let options = SubscribeOptions {
        epsilon: Some(1.0),
        ..Default::default()
    };
    let (_sender, mut receiver) = subscriber(&router, "/fader/**", options).await;
    tokio::time::sleep(Duration::from_millis(100)).await;

    let writer = Clasp::connect_to(&router.url()).await.unwrap();
    // Paced, so the outbound queue does not coalesce them first.
    for i in 0..=50 {
        writer.set("/fader/1", f64::from(i) * 0.1).await.unwrap();
        tokio::time::sleep(Duration::from_millis(3)).await;
    }
    let got = values(&mut receiver, "/fader/1", Duration::from_millis(500)).await;
    assert_eq!(
        got,
        [0.0, 1.0, 2.0, 3.0, 4.0, 5.0],
        "0, then each step of 1.0 or more"
    );
}

#[tokio::test]
async fn a_subscriber_without_options_gets_every_update() {
    let router = TestRouter::start().await;
    let (_sender, mut receiver) =
        subscriber(&router, "/fader/**", SubscribeOptions::default()).await;
    tokio::time::sleep(Duration::from_millis(100)).await;

    let writer = Clasp::connect_to(&router.url()).await.unwrap();
    for i in 0..100 {
        writer.set("/fader/1", f64::from(i)).await.unwrap();
        tokio::time::sleep(Duration::from_millis(3)).await;
    }
    let got = values(&mut receiver, "/fader/1", Duration::from_millis(500)).await;
    assert_eq!(got.len(), 100);
}
