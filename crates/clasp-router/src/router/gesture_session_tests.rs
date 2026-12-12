//! A closed session's gestures leave the registry.

use super::session_lifecycle_tests::{eventually, Peer};
use super::*;
use clasp_core::{GesturePhase, PublishMessage};

#[tokio::test]
async fn a_closed_sessions_gestures_are_dropped() {
    let router = Router::new(RouterConfig {
        gesture_coalescing: true,
        gesture_coalesce_interval_ms: 16,
        ..RouterConfig::default()
    });
    router.ensure_background_tasks();
    let registry = Arc::clone(router.gesture_registry.as_ref().unwrap());

    let peer = Peer::connect_with_token(&router, None).await;
    peer.send(Message::Publish(PublishMessage {
        address: "/touch".to_string(),
        signal: Some(SignalType::Gesture),
        phase: Some(GesturePhase::Start),
        id: Some(1),
        value: None,
        payload: None,
        samples: None,
        rate: None,
        timestamp: None,
        timeline: None,
    }))
    .await;
    assert!(eventually(|| registry.active_count() == 1).await);

    drop(peer);
    assert!(
        eventually(|| registry.active_count() == 0).await,
        "the gesture outlived its session"
    );
}
