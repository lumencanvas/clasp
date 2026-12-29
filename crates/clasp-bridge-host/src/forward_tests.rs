use super::*;
use crate::fake::{set, until, Fake};
use clasp_test_utils::{TestRouter, ValueCollector};
use std::time::Duration;

#[tokio::test]
async fn signals_flow_both_ways_through_the_router() {
    let router = TestRouter::start().await;
    let bridge_client = router.connect_client().await.unwrap();
    let other = router.connect_client().await.unwrap();
    let seen = ValueCollector::new();
    other
        .subscribe("/fake/**", seen.callback_ref())
        .await
        .unwrap();

    let fake = Fake::default();
    let bridge = fake.bridge();
    let how = Forwarding::default();
    let activity = Arc::clone(&how.activity);
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let run = tokio::spawn(async move {
        forward_with(
            bridge,
            &bridge_client,
            async {
                let _ = stopped.await;
            },
            how,
        )
        .await
    });
    assert!(until(|| activity.forwarding_since().is_some()).await);

    // Protocol input reaches other clients.
    fake.send(set("/fake/in", Value::Int(1))).await;
    assert!(seen.wait_for_count(1, Duration::from_secs(5)).await);
    assert_eq!(seen.values()[0], ("/fake/in".to_string(), Value::Int(1)));

    // Protocol events reach other clients too.
    fake.send(BridgeEvent::ToClasp(Box::new(Message::Publish(
        clasp_core::PublishMessage {
            address: "/fake/hit".into(),
            signal: Some(SignalType::Event),
            value: None,
            payload: Some(Value::Int(7)),
            samples: None,
            rate: None,
            id: None,
            phase: None,
            timestamp: None,
            timeline: None,
        },
    ))))
    .await;
    assert!(seen.wait_for_count(2, Duration::from_secs(5)).await);

    // A bundle (OSC sends these) arrives whole, and counts each message.
    let bundled = match set("/fake/b", Value::Int(4)) {
        BridgeEvent::ToClasp(m) => *m,
        _ => unreachable!(),
    };
    fake.send(BridgeEvent::ToClasp(Box::new(Message::Bundle(
        clasp_core::BundleMessage {
            timestamp: None,
            messages: vec![bundled.clone(), bundled],
        },
    ))))
    .await;
    assert!(seen.wait_for_count(3, Duration::from_secs(5)).await);
    assert!(seen
        .values()
        .contains(&("/fake/b".to_string(), Value::Int(4))));
    assert!(until(|| activity.counts().to_router == 4).await);

    // Router writes under the namespace reach the protocol; others do not.
    let output = Arc::clone(&fake.output);
    other.set("/elsewhere", Value::Int(9)).await.unwrap();
    other.set("/fake/out", Value::Int(2)).await.unwrap();
    other.emit("/fake/hit", Value::Int(8)).await.unwrap();
    assert!(until(|| output.lock().iter().any(|(a, _)| a == "/fake/hit")).await);
    tokio::time::sleep(Duration::from_millis(200)).await;
    let out = output.lock().clone();
    assert!(
        !out.contains(&("/fake/in".to_string(), Value::Int(1)))
            && !out.contains(&("/fake/hit".to_string(), Value::Int(7)))
            && !out.iter().any(|(a, _)| a == "/fake/b"),
        "the bridge's own input is not sent back to it: {out:?}"
    );
    assert!(out.iter().all(|(a, _)| a.starts_with("/fake/")), "{out:?}");
    assert!(out.contains(&("/fake/out".to_string(), Value::Int(2))));
    assert!(out.contains(&("/fake/hit".to_string(), Value::Int(8))));

    // Once its echo has passed, the same value from someone else goes out,
    // for SETs and for events.
    other.emit("/fake/hit", Value::Int(7)).await.unwrap();
    other.set("/fake/in", Value::Int(3)).await.unwrap();
    other.set("/fake/in", Value::Int(1)).await.unwrap();
    assert!(
        until(|| output
            .lock()
            .contains(&("/fake/in".to_string(), Value::Int(1))))
        .await,
        "{:?}",
        output.lock()
    );
    assert!(output
        .lock()
        .contains(&("/fake/hit".to_string(), Value::Int(7))));
    let counts = activity.counts();
    assert_eq!(counts.from_router as usize, output.lock().len());
    assert!(counts.last_to_router.is_some() && counts.last_from_router.is_some());

    stop.send(()).unwrap();
    run.await.unwrap().unwrap();
    assert!(activity.forwarding_since().is_none());
    assert_eq!(fake.stops.load(std::sync::atomic::Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_bridge_that_ends_is_reported_and_stopped() {
    let router = TestRouter::start().await;
    let client = router.connect_client().await.unwrap();
    let fake = Fake::default();
    let how = Forwarding::default();
    let activity = Arc::clone(&how.activity);
    let bridge = fake.bridge();
    let ending = fake.clone();
    let run =
        tokio::spawn(
            async move { forward_with(bridge, &client, std::future::pending(), how).await },
        );
    assert!(until(|| activity.forwarding_since().is_some()).await);
    fake.send(BridgeEvent::Connected).await;
    assert!(until(|| matches!(activity.link(), Some(crate::Link::Up { .. }))).await);
    fake.send(BridgeEvent::Error("a bad packet".into())).await;
    assert!(
        until(|| activity
            .last_error()
            .is_some_and(|e| e.text == "a bad packet"))
        .await
    );
    ending.end();
    assert!(matches!(run.await.unwrap(), Err(HostError::Ended)));
    assert_eq!(fake.stops.load(std::sync::atomic::Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_bridge_that_does_not_start_says_why() {
    let router = TestRouter::start().await;
    let client = router.connect_client().await.unwrap();
    let fake = Fake::default();
    fake.fail_starts
        .store(1, std::sync::atomic::Ordering::SeqCst);
    let ended = forward_with(
        fake.bridge(),
        &client,
        std::future::pending(),
        Forwarding::default(),
    )
    .await;
    match ended {
        Err(HostError::Start(why)) => assert!(why.contains("in use"), "{why}"),
        other => panic!("expected a start error, got {other:?}"),
    }
}

/// A bridge to equipment that keeps its own state is not handed what the
/// router held from before as if someone had just written it; it gets
/// those apart. What it announces reaches the router.
#[tokio::test]
async fn held_values_reach_a_stateful_bridge_apart_and_announcements_pass() {
    let router = Arc::new(clasp_router::Router::default());
    let test_router = TestRouter::start_with_shared_router(Arc::clone(&router)).await;
    let other = test_router.connect_client().await.unwrap();
    other.set("/fake/setpoint", Value::Int(40)).await.unwrap();
    let bridge_client = test_router.connect_client().await.unwrap();

    let fake = Fake::default();
    fake.keeps_state
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let how = Forwarding::default();
    let activity = Arc::clone(&how.activity);
    let bridge = fake.bridge();
    let run = tokio::spawn(async move {
        forward_with(bridge, &bridge_client, std::future::pending(), how).await
    });
    assert!(until(|| activity.forwarding_since().is_some()).await);
    let held = Arc::clone(&fake.held);
    assert!(
        until(|| held
            .lock()
            .contains(&("/fake/setpoint".to_string(), Value::Int(40))))
        .await
    );
    assert!(fake.output.lock().is_empty(), "{:?}", fake.output.lock());

    // A write made now goes out as one.
    other.set("/fake/setpoint", Value::Int(50)).await.unwrap();
    let output = Arc::clone(&fake.output);
    assert!(
        until(|| output
            .lock()
            .contains(&("/fake/setpoint".to_string(), Value::Int(50))))
        .await
    );

    fake.send(BridgeEvent::ToClasp(Box::new(Message::Announce(
        clasp_core::AnnounceMessage {
            namespace: "/fake".into(),
            signals: vec![clasp_core::SignalDefinition {
                address: "/fake/setpoint".into(),
                signal_type: SignalType::Param,
                datatype: Some("f64".into()),
                access: Some("rw".into()),
                meta: Some(clasp_core::SignalMeta {
                    unit: Some("bar".into()),
                    range: Some((0.0, 100.0)),
                    default: None,
                    description: None,
                }),
            }],
            meta: None,
        },
    ))))
    .await;
    assert!(
        until(|| router.state().query_signals("/fake/**").iter().any(|s| s
            .meta
            .as_ref()
            .and_then(|m| m.unit.as_deref())
            == Some("bar")))
        .await
    );
    assert_eq!(output.lock().len(), 1, "{:?}", output.lock());
    run.abort();
}

#[test]
fn a_held_value_does_not_use_up_the_record_of_a_value_sent() {
    // The bridge's first read went out, then the snapshot answering its
    // SUBSCRIBE arrived holding the same value, then the SET came back.
    let echoes = Arc::new(Echoes::default());
    let activity = Arc::new(Activity::default());
    let (to_bridge, mut from_router) = mpsc::channel(8);
    let overflow = Arc::new(Overflow::default());
    echoes.sent("/s7/run", &Value::Bool(true));
    queue(&echoes, &to_bridge, &overflow, &activity, true)(Value::Bool(true), "/s7/run");
    queue(&echoes, &to_bridge, &overflow, &activity, false)(Value::Bool(true), "/s7/run");
    let held = from_router.try_recv().unwrap();
    assert!(held.held, "the snapshot reaches the bridge as held");
    assert!(
        from_router.try_recv().is_err(),
        "the SET coming back is the bridge's own, not a write"
    );
}

#[test]
fn a_full_queue_keeps_the_newest_value_of_each_address() {
    let echoes = Arc::new(Echoes::default());
    let activity = Arc::new(Activity::default());
    let (to_bridge, mut from_router) = mpsc::channel(1);
    let overflow = Arc::new(Overflow::default());
    let send = queue(&echoes, &to_bridge, &overflow, &activity, false);
    for n in 0..5 {
        send(Value::Int(n), "/plc/speed");
    }
    send(Value::Int(9), "/plc/valve");
    // While anything waits, nothing overtakes it through the queue.
    let _ = from_router.try_recv().unwrap();
    send(Value::Int(7), "/plc/speed");
    assert!(from_router.try_recv().is_err());
    let waiting: Vec<(String, Value)> = overflow
        .take()
        .into_iter()
        .map(|o| (o.address, o.value))
        .collect();
    assert_eq!(
        waiting,
        vec![
            ("/plc/speed".to_string(), Value::Int(7)),
            ("/plc/valve".to_string(), Value::Int(9)),
        ]
    );
}
