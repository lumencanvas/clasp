//! What a pod sends after a NATS outage: the latest SET per address and
//! recent events, not its backlog. Needs `NATS_SERVER_BIN`; ignored by
//! default.

use super::test_server::Server;
use super::*;
use clasp_core::{codec, GesturePhase, Message, PublishMessage, SetMessage, SignalType, Value};
use std::time::Duration;

fn set(address: &str, v: i64) -> Bytes {
    codec::encode(&Message::Set(SetMessage {
        address: address.into(),
        value: Value::Int(v),
        revision: Some(v as u64),
        lock: false,
        unlock: false,
        ttl: None,
    }))
    .unwrap()
}

fn publish(signal: SignalType, phase: Option<GesturePhase>, v: i64) -> Bytes {
    codec::encode(&Message::Publish(PublishMessage {
        address: "/t/p".into(),
        signal: Some(signal),
        value: Some(Value::Int(v)),
        payload: None,
        samples: None,
        rate: None,
        id: Some(1),
        phase,
        timestamp: None,
        timeline: None,
    }))
    .unwrap()
}

/// What a received frame was, as `(kind, address or signal, value)`.
fn describe(payload: &[u8]) -> String {
    match codec::decode(payload).unwrap().0 {
        Message::Set(s) => format!("set {} {:?}", s.address, s.value),
        Message::Publish(p) => format!(
            "{:?} {:?} {:?}",
            p.signal.unwrap(),
            p.phase,
            p.value.unwrap()
        ),
        other => format!("{other:?}"),
    }
}

#[tokio::test]
#[ignore = "requires NATS_SERVER_BIN pointing at a nats-server binary"]
async fn after_an_outage_only_the_latest_sets_and_recent_events_are_sent() {
    let bin = std::env::var("NATS_SERVER_BIN").expect("NATS_SERVER_BIN");
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let mut server = Server::start(&bin, port);
    let url = format!("nats://127.0.0.1:{port}");

    // The cut pod retries every 1.5 s, so the receiver below is subscribed
    // on the restarted server before the cut pod is back.
    let options =
        async_nats::ConnectOptions::new().reconnect_delay_callback(|_| Duration::from_millis(1500));
    let (cut, _rx) = NatsSignalBus::connect_with_options(
        &url,
        "pod-cut",
        options,
        NatsSignalBus::DEFAULT_INBOUND_CAPACITY,
    )
    .await
    .unwrap();
    cut.set_max_event_age(Duration::from_secs(3));

    server.stop();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while cut.health().connected {
        assert!(tokio::time::Instant::now() < deadline, "never disconnected");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let send = |subject: &'static str, payload: Bytes| {
        let cut = &cut;
        async move { cut.publish(subject, payload).await.unwrap() }
    };
    send("clasp.t.e", publish(SignalType::Event, None, 1)).await;
    tokio::time::sleep(Duration::from_millis(3500)).await;
    for v in 1..=3 {
        send("clasp.t.x", set("/t/x", v)).await;
    }
    send("clasp.t.y", set("/t/y", 1)).await;
    send("clasp.t.s", publish(SignalType::Stream, None, 1)).await;
    send(
        "clasp.t.g",
        publish(SignalType::Gesture, Some(GesturePhase::Move), 1),
    )
    .await;
    send(
        "clasp.t.g",
        publish(SignalType::Gesture, Some(GesturePhase::End), 2),
    )
    .await;
    send("clasp.t.e", publish(SignalType::Event, None, 2)).await;

    server.restart();
    let (receiver, mut inbound) = NatsSignalBus::connect(&url, "pod-rx").await.unwrap();
    receiver.subscribe("clasp.t.>").await.unwrap();
    receiver.client().flush().await.unwrap();

    let mut got = Vec::new();
    let end = tokio::time::Instant::now() + Duration::from_secs(5);
    while let Ok(Some(signal)) = tokio::time::timeout_at(end, inbound.recv()).await {
        got.push(describe(&signal.payload));
    }
    assert_eq!(
        got,
        vec![
            "set /t/x Int(3)",
            "set /t/y Int(1)",
            "Gesture Some(End) Int(2)",
            "Event Some(Start) Int(2)",
        ],
        "only the latest SETs, the gesture's end and the recent event"
    );
    // Replaced SETs (2), the stream sample, the gesture move, the old event.
    assert_eq!(cut.stale_publishes(), 5);
    assert_eq!(cut.dropped_publishes(), 0);
}
