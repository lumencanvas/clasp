//! Resumable subscriptions on the in-memory event log.

use super::peer_harness::*;
use super::*;
use crate::test_fakes::ActiveBus;
use clasp_core::SubscribeMessage;
use tokio::sync::mpsc;

fn replay_router(patterns: &[&str]) -> Router {
    Router::new(RouterConfig::default()).with_event_log(Arc::new(
        crate::event_log::EventLog::new(crate::event_log::ReplayConfig {
            patterns: patterns.iter().map(|p| p.to_string()).collect(),
            ..Default::default()
        })
        .unwrap(),
    ))
}

fn subscribe_resume(id: u32, pattern: &str, resume: Option<u64>) -> Message {
    Message::Subscribe(SubscribeMessage {
        id,
        pattern: pattern.to_string(),
        types: vec![],
        options: Some(clasp_core::SubscribeOptions {
            resume,
            ..Default::default()
        }),
    })
}

/// (seq, address) of every LOGGED the peer received, in order.
fn logged(peer: &Peer) -> Vec<(u64, String)> {
    peer.sent
        .lock()
        .iter()
        .filter_map(|m| match m {
            Message::Logged(l) => Some((l.seq, l.publish.address.clone())),
            _ => None,
        })
        .collect()
}

/// The log position in the ACK for subscription `id`, if it came.
fn resume_ack(peer: &Peer, id: u32) -> Option<u64> {
    peer.sent.lock().iter().find_map(|m| match m {
        Message::Ack(a) if a.correlation_id == Some(id) => a.revision,
        _ => None,
    })
}

fn welcome_features(peer: &Peer) -> Vec<String> {
    peer.sent
        .lock()
        .iter()
        .find_map(|m| match m {
            Message::Welcome(w) => Some(w.features.clone()),
            _ => None,
        })
        .expect("welcome")
}

fn publish_msg(address: &str) -> clasp_core::PublishMessage {
    let Message::Publish(publish) = Peer::publish(address) else {
        unreachable!()
    };
    publish
}

#[tokio::test]
async fn welcome_advertises_resume_only_with_an_event_log() {
    let plain = Peer::connect(&Router::new(RouterConfig::default())).await;
    assert!(!welcome_features(&plain).contains(&"resume".to_string()));
    let logged = Peer::connect(&replay_router(&["/chat/**"])).await;
    assert!(welcome_features(&logged).contains(&"resume".to_string()));
}

/// The phase 5 gate: an Event published while a subscriber is
/// disconnected is delivered when it reconnects with its cursor.
#[tokio::test]
async fn a_resumed_subscription_gets_the_events_it_missed() {
    let router = replay_router(&["/chat/**"]);
    let log = Arc::clone(router.event_log.as_ref().unwrap());
    let writer = Peer::connect(&router).await;
    // Published before anyone subscribes: a live start does not get it.
    let before = log.last_seq();
    writer.send(Peer::publish("/chat/0")).await;
    assert!(eventually(|| log.last_seq() == before + 1).await);

    let reader = Peer::connect(&router).await;
    reader
        .send(subscribe_resume(1, "/chat/**", Some(u64::MAX)))
        .await;
    assert!(eventually(|| resume_ack(&reader, 1).is_some()).await);
    assert_eq!(
        resume_ack(&reader, 1),
        Some(before + 1),
        "the ACK gives the position even when nothing was sent"
    );
    writer.send(Peer::publish("/chat/1")).await;
    assert!(eventually(|| logged(&reader).len() == 1).await);
    assert_eq!(logged(&reader)[0].1, "/chat/1");
    let cursor = logged(&reader)[0].0;

    // The reader goes away; three more events are published.
    drop(reader);
    assert!(eventually(|| router.sessions.len() == 1).await);
    writer.send(Peer::publish("/chat/2")).await;
    writer.send(Peer::publish("/lights/1")).await;
    writer.send(Peer::publish("/chat/3")).await;
    assert!(eventually(|| router.event_log.as_ref().unwrap().last_seq() == cursor + 2).await);

    // It comes back with its cursor and gets exactly what it missed.
    let back = Peer::connect(&router).await;
    back.send(subscribe_resume(1, "/chat/**", Some(cursor)))
        .await;
    assert!(eventually(|| resume_ack(&back, 1).is_some()).await);
    assert_eq!(
        logged(&back),
        vec![
            (cursor + 1, "/chat/2".to_string()),
            (cursor + 2, "/chat/3".to_string())
        ]
    );
    assert_eq!(resume_ack(&back, 1), Some(cursor + 2));
    assert_eq!(errors(&back), 0, "no expired cursor");

    // And then live events, still numbered.
    writer.send(Peer::publish("/chat/4")).await;
    assert!(eventually(|| logged(&back).len() == 3).await);
    assert_eq!(logged(&back)[2], (cursor + 3, "/chat/4".to_string()));
}

/// Subscriptions that do not ask for resume, and events that are not
/// logged, are delivered as plain PUBLISH, as before.
#[tokio::test]
async fn plain_subscriptions_and_unlogged_events_are_unchanged() {
    let router = replay_router(&["/chat/**"]);
    let plain = Peer::connect(&router).await;
    plain.send(subscribe_resume(1, "/**", None)).await;
    let resumable = Peer::connect(&router).await;
    resumable
        .send(subscribe_resume(1, "/**", Some(u64::MAX)))
        .await;
    assert!(eventually(|| resume_ack(&resumable, 1).is_some()).await);
    let writer = Peer::connect(&router).await;

    writer.send(Peer::publish("/chat/1")).await;
    writer
        .send(publish_as("/chat/2", Some(SignalType::Stream)))
        .await;
    writer.send(Peer::publish("/lights/1")).await;

    assert!(eventually(|| published(&plain).len() == 3).await);
    assert!(logged(&plain).is_empty());
    assert!(eventually(|| published(&resumable).len() == 2).await);
    assert_eq!(
        logged(&resumable)
            .into_iter()
            .map(|(_, a)| a)
            .collect::<Vec<_>>(),
        vec!["/chat/1".to_string()],
        "only the event on a logged address is LOGGED"
    );
    assert!(
        published(&writer).is_empty() && logged(&writer).is_empty(),
        "no echo"
    );
}

/// A PUBLISH inside a BUNDLE is logged like a standalone one.
#[tokio::test]
async fn bundled_events_are_logged() {
    let router = replay_router(&["/chat/**"]);
    let reader = Peer::connect(&router).await;
    reader
        .send(subscribe_resume(1, "/chat/**", Some(u64::MAX)))
        .await;
    assert!(eventually(|| resume_ack(&reader, 1).is_some()).await);
    let writer = Peer::connect(&router).await;
    writer
        .send(Message::Bundle(clasp_core::BundleMessage {
            timestamp: None,
            messages: vec![Peer::publish("/chat/1")],
        }))
        .await;
    assert!(eventually(|| logged(&reader).len() == 1).await);
}

/// The author of a logged event does not get it back, as with PUBLISH.
#[tokio::test]
async fn a_resumable_author_does_not_get_its_own_event_back() {
    let router = replay_router(&["/chat/**"]);
    let author = Peer::connect(&router).await;
    author
        .send(subscribe_resume(1, "/chat/**", Some(u64::MAX)))
        .await;
    assert!(eventually(|| resume_ack(&author, 1).is_some()).await);
    let other = Peer::connect(&router).await;
    other
        .send(subscribe_resume(1, "/chat/**", Some(u64::MAX)))
        .await;
    assert!(eventually(|| resume_ack(&other, 1).is_some()).await);

    author.send(Peer::publish("/chat/mine")).await;
    assert!(eventually(|| logged(&other).len() == 1).await);
    other.send(Peer::publish("/chat/theirs")).await;
    assert!(eventually(|| !logged(&author).is_empty()).await);
    assert_eq!(
        logged(&author)
            .into_iter()
            .map(|(_, a)| a)
            .collect::<Vec<_>>(),
        vec!["/chat/theirs".to_string()]
    );
}

/// After a resumable subscription is removed, the session's other
/// subscriptions get logged events as plain PUBLISH again.
#[tokio::test]
async fn an_unsubscribed_resumable_subscription_stops_getting_logged() {
    let router = replay_router(&["/chat/**"]);
    let reader = Peer::connect(&router).await;
    reader
        .send(subscribe_resume(1, "/chat/**", Some(u64::MAX)))
        .await;
    reader.send(subscribe_resume(2, "/**", None)).await;
    reader
        .send(Message::Unsubscribe(clasp_core::UnsubscribeMessage {
            id: 1,
        }))
        .await;
    // Messages from one session are handled in order, so this ACK means
    // the unsubscribe has been applied.
    reader
        .send(subscribe_resume(3, "/other/**", Some(u64::MAX)))
        .await;
    assert!(eventually(|| resume_ack(&reader, 3).is_some()).await);

    let writer = Peer::connect(&router).await;
    writer.send(Peer::publish("/chat/1")).await;
    assert!(eventually(|| published(&reader).len() == 1).await);
    assert!(logged(&reader).is_empty());
}

/// A cursor older than what the log still holds gets a 410 before the
/// replay, so the client knows it missed events.
#[tokio::test]
async fn an_expired_cursor_is_reported() {
    let router = Router::new(RouterConfig::default()).with_event_log(Arc::new(
        crate::event_log::EventLog::new(crate::event_log::ReplayConfig {
            patterns: vec!["/chat/**".into()],
            max_events: 1,
            ..Default::default()
        })
        .unwrap(),
    ));
    let writer = Peer::connect(&router).await;
    let log = Arc::clone(router.event_log.as_ref().unwrap());
    let base = log.last_seq();
    writer.send(Peer::publish("/chat/1")).await;
    writer.send(Peer::publish("/chat/2")).await;
    writer.send(Peer::publish("/chat/3")).await;
    assert!(eventually(|| log.last_seq() == base + 3).await);
    let last = log.last_seq();

    let reader = Peer::connect(&router).await;
    reader
        .send(subscribe_resume(1, "/chat/**", Some(last - 2)))
        .await;
    assert!(eventually(|| resume_ack(&reader, 1).is_some()).await);
    assert_eq!(last_error(&reader), Some(410));
    assert_eq!(logged(&reader), vec![(last, "/chat/3".to_string())]);
}

/// Events that reach a session while one of its subscriptions catches
/// up are sent in sequence order with the replay, not after it.
#[tokio::test]
async fn events_held_during_a_catch_up_are_merged_in_order() {
    let router = replay_router(&["/**"]);
    let log = Arc::clone(router.event_log.as_ref().unwrap());
    let reader = Peer::connect(&router).await;
    // A live resumable subscription on /other.
    reader
        .send(subscribe_resume(1, "/other/**", Some(u64::MAX)))
        .await;
    assert!(eventually(|| resume_ack(&reader, 1).is_some()).await);

    let author = "someone".to_string();
    let first = log
        .memory()
        .unwrap()
        .append(&publish_msg("/chat/a"), &author, |e| e.seq)
        .unwrap();
    // An event for /other that, as far as the session knows, arrived
    // during the catch-up below.
    let held = log
        .memory()
        .unwrap()
        .append(&publish_msg("/other/x"), &author, |e| e.clone())
        .unwrap();
    log.memory()
        .unwrap()
        .append(&publish_msg("/chat/b"), &author, |e| e.seq)
        .unwrap();
    let session = router
        .sessions
        .iter()
        .next()
        .map(|e| Arc::clone(e.value()))
        .unwrap();
    session.resume_state().pending = Some(vec![held]);

    reader
        .send(subscribe_resume(2, "/chat/**", Some(first - 1)))
        .await;
    assert!(eventually(|| resume_ack(&reader, 2).is_some()).await);
    let seqs: Vec<u64> = logged(&reader).into_iter().map(|(s, _)| s).collect();
    assert_eq!(seqs, vec![first, first + 1, first + 2]);
    assert!(
        session.resume_state().pending.is_none(),
        "the hold is lifted"
    );
}

/// Resuming while events keep arriving: the session gets every logged
/// event once, in sequence order, across the replay and the live tail.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_catch_up_under_live_traffic_stays_in_order() {
    let router = Router::new(RouterConfig {
        rate_limit_burst: 0,
        rate_limiting_enabled: false,
        ..Default::default()
    })
    .with_event_log(Arc::new(
        crate::event_log::EventLog::new(crate::event_log::ReplayConfig {
            patterns: vec!["/chat/**".into()],
            ..Default::default()
        })
        .unwrap(),
    ));
    let log = Arc::clone(router.event_log.as_ref().unwrap());
    let writer = Peer::connect(&router).await;
    let start = log.last_seq();
    for i in 0..2000 {
        writer.send(Peer::publish(&format!("/chat/{i}"))).await;
    }
    assert!(eventually(|| log.last_seq() == start + 2000).await);

    let reader = Peer::connect(&router).await;
    let live = tokio::spawn(async move {
        for i in 0..2000 {
            writer.send(Peer::publish(&format!("/chat/live/{i}"))).await;
        }
        writer
    });
    reader
        .send(subscribe_resume(1, "/chat/**", Some(start)))
        .await;
    let _writer = live.await.unwrap();
    assert!(eventually(|| log.last_seq() == start + 4000).await);
    assert!(
        eventually(|| logged(&reader).len() == 4000).await,
        "got {}",
        logged(&reader).len()
    );
    let seqs: Vec<u64> = logged(&reader).into_iter().map(|(s, _)| s).collect();
    let expected: Vec<u64> = (start + 1..=start + 4000).collect();
    assert!(seqs == expected, "out of order or duplicated");
}

/// Cursors from an in-memory log mean nothing on another pod.
#[tokio::test]
async fn an_in_memory_event_log_is_refused_in_a_cluster() {
    let (_tx, rx) = mpsc::channel(8);
    let router = replay_router(&["/chat/**"]).with_signal_bus(Arc::new(ActiveBus), rx);
    let server = clasp_transport::WebSocketServer::bind("127.0.0.1:0")
        .await
        .unwrap();
    // A router that accepted the configuration would serve forever.
    let err = tokio::time::timeout(Duration::from_secs(5), router.serve_on(server))
        .await
        .expect("serve_on must refuse an in-memory event log in a cluster")
        .unwrap_err();
    assert!(err.to_string().contains("event log"), "{err}");
}
