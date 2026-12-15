//! Tests for raw sends and cross-pod delivery, moved here from the
//! handlers with the code they test.

use super::*;
use crate::state::RouterState;
use bytes::Bytes;
use clasp_core::SignalType;
use clasp_core::{codec, Message};
use clasp_transport::{DropPolicy, PushOutcome, TransportSender};

/// A sender whose classified-send always reports a fixed outcome, so the
/// drop-accounting branch can be tested deterministically.
struct MockSender {
    outcome: PushOutcome,
}

#[async_trait::async_trait]
impl TransportSender for MockSender {
    async fn send(&self, _data: Bytes) -> clasp_transport::Result<()> {
        Ok(())
    }
    fn try_send(&self, _data: Bytes) -> clasp_transport::Result<()> {
        Ok(())
    }
    fn try_send_classified(
        &self,
        _data: Bytes,
        _policy: DropPolicy,
        _key: Option<std::sync::Arc<str>>,
    ) -> clasp_transport::Result<PushOutcome> {
        Ok(self.outcome)
    }
    fn is_connected(&self) -> bool {
        true
    }
    async fn close(&self) -> clasp_transport::Result<()> {
        Ok(())
    }
}

fn session_with(outcome: PushOutcome) -> Arc<Session> {
    Arc::new(Session::new(
        Arc::new(MockSender { outcome }),
        "mock".to_string(),
        vec![],
    ))
}

/// A sender that records every send, so a fan-out test can assert which
/// sessions were reached.
struct RecordingSender {
    recorded: std::sync::Arc<std::sync::Mutex<Vec<Bytes>>>,
}

#[async_trait::async_trait]
impl TransportSender for RecordingSender {
    async fn send(&self, data: Bytes) -> clasp_transport::Result<()> {
        self.recorded.lock().unwrap().push(data);
        Ok(())
    }
    fn try_send(&self, data: Bytes) -> clasp_transport::Result<()> {
        self.recorded.lock().unwrap().push(data);
        Ok(())
    }
    fn try_send_classified(
        &self,
        data: Bytes,
        _policy: DropPolicy,
        _key: Option<std::sync::Arc<str>>,
    ) -> clasp_transport::Result<PushOutcome> {
        self.recorded.lock().unwrap().push(data);
        Ok(PushOutcome::Queued)
    }
    fn is_connected(&self) -> bool {
        true
    }
    async fn close(&self) -> clasp_transport::Result<()> {
        Ok(())
    }
}

/// Wrap an encoded message as the bus would hand it to the router.
fn inbound(payload: &[u8]) -> clasp_bus::InboundSignal {
    clasp_bus::InboundSignal {
        subject: "clasp.test".to_string(),
        origin: "pod-remote".to_string(),
        payload: payload.to_vec(),
    }
}

fn recording_session(recorded: std::sync::Arc<std::sync::Mutex<Vec<Bytes>>>) -> Arc<Session> {
    Arc::new(Session::new(
        Arc::new(RecordingSender { recorded }),
        "rec".to_string(),
        vec![],
    ))
}

/// A cross-pod signal whose address starts with a multibyte character must
/// not panic the bus inbound task (it would stop all cross-pod delivery).
/// Since addresses must start with '/', the decoder refuses it outright.
#[test]
fn deliver_inbound_survives_multibyte_leading_address() {
    use crate::subscription::{Subscription, SubscriptionManager};
    use clasp_core::{PublishMessage, SetMessage, SubscribeOptions, Value};

    let subscriptions = Arc::new(SubscriptionManager::new());
    subscriptions.add(
        Subscription::new(
            1,
            "s1".to_string(),
            "/**",
            vec![],
            SubscribeOptions::default(),
        )
        .unwrap(),
    );
    let sessions: Arc<DashMap<SessionId, Arc<Session>>> = Arc::new(DashMap::new());
    let rec = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    sessions.insert("s1".to_string(), recording_session(rec.clone()));
    let state = Arc::new(RouterState::new());

    let publish = Message::Publish(PublishMessage {
        address: "\u{e9}/x".to_string(),
        signal: Some(SignalType::Event),
        value: Some(Value::Int(1)),
        payload: None,
        samples: None,
        rate: None,
        id: None,
        phase: None,
        timestamp: None,
        timeline: None,
    });
    Deliverer::new(
        Arc::clone(&sessions),
        Arc::clone(&subscriptions),
        Arc::clone(&state),
        None,
    )
    .deliver_inbound(&inbound(&codec::encode(&publish).unwrap()));

    let set = Message::Set(SetMessage {
        address: "\u{1F600}".to_string(),
        value: Value::Int(2),
        revision: Some(1),
        lock: false,
        unlock: false,
        ttl: None,
    });
    Deliverer::new(
        Arc::clone(&sessions),
        Arc::clone(&subscriptions),
        Arc::clone(&state),
        None,
    )
    .deliver_inbound(&inbound(&codec::encode(&set).unwrap()));

    // Neither starts with '/', so the decoder refuses both: no panic and
    // nothing delivered. A multibyte segment after the '/' is delivered.
    assert_eq!(rec.lock().unwrap().len(), 0);
    let set = Message::Set(SetMessage {
        address: "/\u{1F600}".to_string(),
        value: Value::Int(3),
        revision: Some(2),
        lock: false,
        unlock: false,
        ttl: None,
    });
    Deliverer::new(sessions, subscriptions, state, None)
        .deliver_inbound(&inbound(&codec::encode(&set).unwrap()));
    assert_eq!(rec.lock().unwrap().len(), 1);
}

#[test]
fn deliver_inbound_fans_out_to_matching_local_subscribers() {
    use crate::subscription::{Subscription, SubscriptionManager};
    use clasp_core::{PublishMessage, SubscribeOptions, Value};

    let subscriptions = Arc::new(SubscriptionManager::new());
    subscriptions.add(
        Subscription::new(
            1,
            "s1".to_string(),
            "/room/**",
            vec![],
            SubscribeOptions::default(),
        )
        .unwrap(),
    );
    subscriptions.add(
        Subscription::new(
            1,
            "s2".to_string(),
            "/other/**",
            vec![],
            SubscribeOptions::default(),
        )
        .unwrap(),
    );

    let sessions: Arc<DashMap<SessionId, Arc<Session>>> = Arc::new(DashMap::new());
    let rec1 = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let rec2 = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    sessions.insert("s1".to_string(), recording_session(rec1.clone()));
    sessions.insert("s2".to_string(), recording_session(rec2.clone()));

    let pub_msg = PublishMessage {
        address: "/room/42".to_string(),
        signal: Some(SignalType::Event),
        value: Some(Value::Int(7)),
        payload: None,
        samples: None,
        rate: None,
        id: None,
        phase: None,
        timestamp: None,
        timeline: None,
    };
    let payload = codec::encode(&Message::Publish(pub_msg)).unwrap();

    let state = Arc::new(RouterState::new());
    Deliverer::new(
        Arc::clone(&sessions),
        Arc::clone(&subscriptions),
        Arc::clone(&state),
        None,
    )
    .deliver_inbound(&inbound(&payload));

    assert_eq!(
        rec1.lock().unwrap().len(),
        1,
        "the matching subscriber receives the inbound signal"
    );
    assert!(
        rec2.lock().unwrap().is_empty(),
        "a non-matching subscriber is not delivered to"
    );
}

#[test]
fn deliver_inbound_ignores_non_publish_and_garbage() {
    use crate::subscription::SubscriptionManager;

    let subscriptions = Arc::new(SubscriptionManager::new());
    let sessions: Arc<DashMap<SessionId, Arc<Session>>> = Arc::new(DashMap::new());
    let state = Arc::new(RouterState::new());

    // Garbage bytes: decode fails, no panic, no-op.
    Deliverer::new(
        Arc::clone(&sessions),
        Arc::clone(&subscriptions),
        Arc::clone(&state),
        None,
    )
    .deliver_inbound(&inbound(b"\xff\xff not a frame"));
    // A message that is neither PUBLISH nor SET is ignored.
    let ping = codec::encode(&Message::Ping).unwrap();
    Deliverer::new(
        Arc::clone(&sessions),
        Arc::clone(&subscriptions),
        Arc::clone(&state),
        None,
    )
    .deliver_inbound(&inbound(&ping));
}

#[test]
fn deliver_inbound_set_breaks_an_equal_revision_tie_by_publishing_pod() {
    use crate::subscription::SubscriptionManager;
    use clasp_core::state::ClusterRevisions;
    use clasp_core::{SetMessage, Value};

    let subscriptions = Arc::new(SubscriptionManager::new());
    let sessions: Arc<DashMap<SessionId, Arc<Session>>> = Arc::new(DashMap::new());
    let remote_set = |value: i64, origin: &str| {
        let payload = codec::encode(&Message::Set(SetMessage {
            address: "/tie/x".to_string(),
            value: Value::Int(value),
            revision: Some(500),
            lock: false,
            unlock: false,
            ttl: None,
        }))
        .unwrap();
        clasp_bus::InboundSignal {
            subject: "clasp.tie.x".to_string(),
            origin: origin.to_string(),
            payload: payload.to_vec(),
        }
    };
    // This pod is "pod-m" and wrote the address at revision 500.
    let state = Arc::new(RouterState::new());
    state.set_cluster_revisions(ClusterRevisions::with_clock("pod-m", Arc::new(|| 500)));
    state
        .set(
            "/tie/x",
            Value::Int(1),
            &"s1".to_string(),
            None,
            false,
            false,
            None,
        )
        .unwrap();
    assert_eq!(state.get_state("/tie/x").unwrap().revision, 500);

    // The same revision from a lower pod id loses.
    Deliverer::new(
        Arc::clone(&sessions),
        Arc::clone(&subscriptions),
        Arc::clone(&state),
        None,
    )
    .deliver_inbound(&remote_set(2, "pod-a"));
    assert_eq!(state.get("/tie/x"), Some(Value::Int(1)));

    // The same revision from a higher pod id wins and records that pod.
    Deliverer::new(
        Arc::clone(&sessions),
        Arc::clone(&subscriptions),
        Arc::clone(&state),
        None,
    )
    .deliver_inbound(&remote_set(3, "pod-z"));
    assert_eq!(state.get("/tie/x"), Some(Value::Int(3)));
    let held = state.get_state("/tie/x").unwrap();
    assert_eq!(held.revision, 500);
    assert_eq!(held.origin.as_deref(), Some("pod-z"));

    // A redelivery of that write is a duplicate.
    Deliverer::new(
        Arc::clone(&sessions),
        Arc::clone(&subscriptions),
        Arc::clone(&state),
        None,
    )
    .deliver_inbound(&remote_set(4, "pod-z"));
    assert_eq!(state.get("/tie/x"), Some(Value::Int(3)));
}

#[test]
fn deliver_inbound_applies_remote_set_and_fans_out_when_fresh() {
    use crate::subscription::{Subscription, SubscriptionManager};
    use clasp_core::{SetMessage, SubscribeOptions, Value};

    let subscriptions = Arc::new(SubscriptionManager::new());
    subscriptions.add(
        Subscription::new(
            1,
            "s1".to_string(),
            "/state/**",
            vec![],
            SubscribeOptions::default(),
        )
        .unwrap(),
    );
    let sessions: Arc<DashMap<SessionId, Arc<Session>>> = Arc::new(DashMap::new());
    let rec1 = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    sessions.insert("s1".to_string(), recording_session(rec1.clone()));
    let state = Arc::new(RouterState::new());

    // A remote SET carrying its assigned revision applies to local state and
    // fans out to the matching Param subscriber.
    let set_msg = SetMessage {
        address: "/state/x".to_string(),
        value: Value::Int(42),
        revision: Some(5),
        lock: false,
        unlock: false,
        ttl: None,
    };
    let payload = codec::encode(&Message::Set(set_msg)).unwrap();
    Deliverer::new(
        Arc::clone(&sessions),
        Arc::clone(&subscriptions),
        Arc::clone(&state),
        None,
    )
    .deliver_inbound(&inbound(&payload));

    assert_eq!(
        state.get("/state/x"),
        Some(Value::Int(42)),
        "cache converged"
    );
    assert_eq!(rec1.lock().unwrap().len(), 1, "fresh remote SET delivered");

    // A stale SET (lower revision) neither overwrites state nor delivers.
    let stale = SetMessage {
        address: "/state/x".to_string(),
        value: Value::Int(99),
        revision: Some(3),
        lock: false,
        unlock: false,
        ttl: None,
    };
    let stale_payload = codec::encode(&Message::Set(stale)).unwrap();
    Deliverer::new(
        Arc::clone(&sessions),
        Arc::clone(&subscriptions),
        Arc::clone(&state),
        None,
    )
    .deliver_inbound(&inbound(&stale_payload));

    assert_eq!(
        state.get("/state/x"),
        Some(Value::Int(42)),
        "stale remote SET does not overwrite newer local value"
    );
    assert_eq!(
        rec1.lock().unwrap().len(),
        1,
        "a stale remote SET is not delivered"
    );

    // A SET with no revision cannot be ordered and is dropped.
    let no_rev = SetMessage {
        address: "/state/x".to_string(),
        value: Value::Int(7),
        revision: None,
        lock: false,
        unlock: false,
        ttl: None,
    };
    let no_rev_payload = codec::encode(&Message::Set(no_rev)).unwrap();
    Deliverer::new(
        Arc::clone(&sessions),
        Arc::clone(&subscriptions),
        Arc::clone(&state),
        None,
    )
    .deliver_inbound(&inbound(&no_rev_payload));
    assert_eq!(state.get("/state/x"), Some(Value::Int(42)));
    assert_eq!(rec1.lock().unwrap().len(), 1);
}

#[test]
fn policy_for_maps_each_signal_type() {
    assert_eq!(raw::policy_for(SignalType::Param), DropPolicy::Coalesce);
    assert_eq!(raw::policy_for(SignalType::Stream), DropPolicy::DropOldest);
    assert_eq!(raw::policy_for(SignalType::Gesture), DropPolicy::DropOldest);
    assert_eq!(
        raw::policy_for(SignalType::Timeline),
        DropPolicy::DropOldest
    );
    assert_eq!(raw::policy_for(SignalType::Event), DropPolicy::DropNewest);
}

#[test]
fn delivered_and_coalesced_are_not_drops() {
    for outcome in [PushOutcome::Queued, PushOutcome::Coalesced] {
        let session = session_with(outcome);
        raw::queue_tracked(&session, Bytes::new(), SignalType::Param, None);
        assert_eq!(
            session.total_drops(),
            0,
            "{outcome:?} must not count as a drop"
        );
    }
}

#[test]
fn evicted_and_rejected_are_drops() {
    // Drop-oldest eviction of a stream sample is counted (never
    // disconnects), and the new frame was queued: it counts as delivered.
    let session = session_with(PushOutcome::DroppedOldest);
    assert!(raw::queue_tracked(
        &session,
        Bytes::new(),
        SignalType::Stream,
        None
    ));
    assert_eq!(session.drops_by_type(SignalType::Stream), 1);

    // A rejected event is counted and feeds the slow-consumer disconnect.
    let session = session_with(PushOutcome::Rejected);
    assert!(!raw::queue_tracked(
        &session,
        Bytes::new(),
        SignalType::Event,
        None
    ));
    assert_eq!(session.drops_by_type(SignalType::Event), 1);
}
