//! Unit tests for the gesture registry.

use super::*;
use clasp_core::Value;
use std::collections::HashMap;

fn make_gesture(address: &str, id: u32, phase: GesturePhase) -> PublishMessage {
    PublishMessage {
        address: address.to_string(),
        signal: Some(SignalType::Gesture),
        phase: Some(phase),
        id: Some(id),
        value: None,
        payload: Some(Value::Map(Default::default())),
        samples: None,
        rate: None,
        timestamp: None,
        timeline: None,
    }
}

fn make_gesture_with_payload(
    address: &str,
    id: u32,
    phase: GesturePhase,
    payload: Value,
) -> PublishMessage {
    PublishMessage {
        address: address.to_string(),
        signal: Some(SignalType::Gesture),
        phase: Some(phase),
        id: Some(id),
        value: None,
        payload: Some(payload),
        samples: None,
        rate: None,
        timestamp: None,
        timeline: None,
    }
}

#[test]
fn test_start_forwards_immediately() {
    let registry = GestureRegistry::default();
    let msg = make_gesture("/touch", 1, GesturePhase::Start);

    match registry.process("session", &msg) {
        GestureResult::Forward(msgs) => {
            assert_eq!(msgs.len(), 1);
            assert_eq!(msgs[0].phase, Some(GesturePhase::Start));
            assert_eq!(msgs[0].id, Some(1));
        }
        _ => panic!("Expected Forward"),
    }
}

#[test]
fn test_move_gets_buffered() {
    let registry = GestureRegistry::default();

    // Start gesture
    let start = make_gesture("/touch", 1, GesturePhase::Start);
    registry.process("session", &start);

    // Move should be buffered
    let move1 = make_gesture("/touch", 1, GesturePhase::Move);
    match registry.process("session", &move1) {
        GestureResult::Buffered => {}
        _ => panic!("Expected Buffered"),
    }

    // Registry should have active gesture
    assert_eq!(registry.active_count(), 1);
}

#[test]
fn test_move_replaces_previous_move() {
    let registry = GestureRegistry::default();

    // Start gesture
    registry.process("session", &make_gesture("/touch", 1, GesturePhase::Start));

    // First move
    let move1 = make_gesture_with_payload("/touch", 1, GesturePhase::Move, Value::Int(1));
    registry.process("session", &move1);

    // Second move (should replace first)
    let move2 = make_gesture_with_payload("/touch", 1, GesturePhase::Move, Value::Int(2));
    registry.process("session", &move2);

    // End should flush only the second move
    let end = make_gesture("/touch", 1, GesturePhase::End);
    match registry.process("session", &end) {
        GestureResult::Forward(msgs) => {
            assert_eq!(msgs.len(), 2);
            // First message should be the last move (value 2)
            if let Some(Value::Int(v)) = msgs[0].payload.as_ref().and_then(|p| match p {
                Value::Int(i) => Some(Value::Int(*i)),
                _ => None,
            }) {
                assert_eq!(v, 2);
            } else {
                panic!("Expected last move to have value 2");
            }
            assert_eq!(msgs[1].phase, Some(GesturePhase::End));
        }
        _ => panic!("Expected Forward with 2 messages"),
    }
}

#[test]
fn test_end_flushes_buffered_move() {
    let registry = GestureRegistry::default();

    // Start gesture
    let start = make_gesture("/touch", 1, GesturePhase::Start);
    registry.process("session", &start);

    // Buffer some moves
    registry.process("session", &make_gesture("/touch", 1, GesturePhase::Move));
    registry.process("session", &make_gesture("/touch", 1, GesturePhase::Move));

    // End should flush the last move + end
    let end = make_gesture("/touch", 1, GesturePhase::End);
    match registry.process("session", &end) {
        GestureResult::Forward(msgs) => {
            assert_eq!(msgs.len(), 2);
            assert_eq!(msgs[0].phase, Some(GesturePhase::Move));
            assert_eq!(msgs[1].phase, Some(GesturePhase::End));
        }
        _ => panic!("Expected Forward with 2 messages"),
    }

    // Gesture should be removed
    assert_eq!(registry.active_count(), 0);
}

#[test]
fn test_end_without_move() {
    let registry = GestureRegistry::default();

    // Start gesture
    registry.process("session", &make_gesture("/touch", 1, GesturePhase::Start));

    // End without any moves
    let end = make_gesture("/touch", 1, GesturePhase::End);
    match registry.process("session", &end) {
        GestureResult::Forward(msgs) => {
            assert_eq!(msgs.len(), 1);
            assert_eq!(msgs[0].phase, Some(GesturePhase::End));
        }
        _ => panic!("Expected Forward with 1 message"),
    }
}

#[test]
fn test_cancel_flushes_buffered_move() {
    let registry = GestureRegistry::default();

    let start = make_gesture("/touch", 1, GesturePhase::Start);
    registry.process("session", &start);

    registry.process("session", &make_gesture("/touch", 1, GesturePhase::Move));

    let cancel = make_gesture("/touch", 1, GesturePhase::Cancel);
    match registry.process("session", &cancel) {
        GestureResult::Forward(msgs) => {
            assert_eq!(msgs.len(), 2);
            assert_eq!(msgs[0].phase, Some(GesturePhase::Move));
            assert_eq!(msgs[1].phase, Some(GesturePhase::Cancel));
        }
        _ => panic!("Expected Forward with 2 messages"),
    }
}

#[test]
fn test_multiple_gestures_independent() {
    let registry = GestureRegistry::default();

    // Start two gestures
    registry.process("session", &make_gesture("/touch", 1, GesturePhase::Start));
    registry.process("session", &make_gesture("/touch", 2, GesturePhase::Start));

    // Buffer moves for both
    registry.process("session", &make_gesture("/touch", 1, GesturePhase::Move));
    registry.process("session", &make_gesture("/touch", 2, GesturePhase::Move));

    // End gesture 1 - should only flush gesture 1's move
    match registry.process("session", &make_gesture("/touch", 1, GesturePhase::End)) {
        GestureResult::Forward(msgs) => {
            assert_eq!(msgs.len(), 2);
            assert_eq!(msgs[0].id, Some(1));
            assert_eq!(msgs[1].id, Some(1));
        }
        _ => panic!("Expected Forward"),
    }

    // Gesture 2 should still be active
    assert_eq!(registry.active_count(), 1);
}

#[test]
fn test_different_addresses_independent() {
    let registry = GestureRegistry::default();

    // Start gestures on different addresses
    registry.process("session", &make_gesture("/touch1", 1, GesturePhase::Start));
    registry.process("session", &make_gesture("/touch2", 1, GesturePhase::Start));

    // Buffer moves
    registry.process("session", &make_gesture("/touch1", 1, GesturePhase::Move));
    registry.process("session", &make_gesture("/touch2", 1, GesturePhase::Move));

    // End one
    match registry.process("session", &make_gesture("/touch1", 1, GesturePhase::End)) {
        GestureResult::Forward(msgs) => {
            assert_eq!(msgs.len(), 2);
            assert_eq!(msgs[0].address, "/touch1");
            assert_eq!(msgs[1].address, "/touch1");
        }
        _ => panic!("Expected Forward"),
    }

    // Other should still be active
    assert_eq!(registry.active_count(), 1);
}

#[test]
fn test_move_without_start() {
    let registry = GestureRegistry::default();

    // Move without start (late join scenario)
    let move_msg = make_gesture("/touch", 1, GesturePhase::Move);
    match registry.process("session", &move_msg) {
        GestureResult::Forward(msgs) => {
            // Should forward anyway
            assert_eq!(msgs.len(), 1);
            assert_eq!(msgs[0].phase, Some(GesturePhase::Move));
        }
        _ => panic!("Expected Forward for late join"),
    }
}

#[test]
fn test_rapid_start_end() {
    let registry = GestureRegistry::default();

    // Rapid start/end without moves
    registry.process("session", &make_gesture("/touch", 1, GesturePhase::Start));
    let end = make_gesture("/touch", 1, GesturePhase::End);

    match registry.process("session", &end) {
        GestureResult::Forward(msgs) => {
            assert_eq!(msgs.len(), 1);
            assert_eq!(msgs[0].phase, Some(GesturePhase::End));
        }
        _ => panic!("Expected Forward"),
    }
}

#[test]
fn test_concurrent_gestures_same_address() {
    let registry = GestureRegistry::default();

    // Multiple concurrent gestures on same address (multitouch)
    for id in 1..=5 {
        registry.process(
            "session",
            &make_gesture("/multitouch", id, GesturePhase::Start),
        );
        registry.process(
            "session",
            &make_gesture("/multitouch", id, GesturePhase::Move),
        );
    }

    assert_eq!(registry.active_count(), 5);

    // End all
    for id in 1..=5 {
        let end = make_gesture("/multitouch", id, GesturePhase::End);
        match registry.process("session", &end) {
            GestureResult::Forward(msgs) => {
                assert_eq!(msgs.len(), 2); // Move + End
                assert_eq!(msgs[0].id, Some(id));
                assert_eq!(msgs[1].id, Some(id));
            }
            _ => panic!("Expected Forward"),
        }
    }

    assert_eq!(registry.active_count(), 0);
}

#[test]
fn test_flush_stale() {
    let registry = GestureRegistry::new(Duration::from_millis(1));

    // Start and buffer a move
    registry.process("session", &make_gesture("/touch", 1, GesturePhase::Start));
    registry.process("session", &make_gesture("/touch", 1, GesturePhase::Move));

    // Wait for flush interval
    std::thread::sleep(Duration::from_millis(5));

    let flushed = registry.flush_stale();
    assert_eq!(flushed.len(), 1);
    assert_eq!(flushed[0].0, "session");
    assert_eq!(flushed[0].1.phase, Some(GesturePhase::Move));

    // Second flush should be empty (no pending moves)
    let flushed2 = registry.flush_stale();
    assert!(flushed2.is_empty());
}

#[test]
fn test_flush_stale_multiple_gestures() {
    let registry = GestureRegistry::new(Duration::from_millis(1));

    // Start multiple gestures
    for id in 1..=3 {
        registry.process("session", &make_gesture("/touch", id, GesturePhase::Start));
        registry.process("session", &make_gesture("/touch", id, GesturePhase::Move));
    }

    std::thread::sleep(Duration::from_millis(5));

    let flushed = registry.flush_stale();
    assert_eq!(flushed.len(), 3);

    // All should still be active
    assert_eq!(registry.active_count(), 3);
}

#[test]
fn test_cleanup_stale() {
    let registry = GestureRegistry::default();

    // Start a gesture
    registry.process("session", &make_gesture("/touch", 1, GesturePhase::Start));
    assert_eq!(registry.active_count(), 1);

    // Cleanup shouldn't remove recent gesture
    registry.cleanup_stale(Duration::from_secs(300));
    assert_eq!(registry.active_count(), 1);

    // But should remove very old ones (simulated by setting started_at in past)
    // This is harder to test without exposing internals, so we test the behavior
    // by ensuring cleanup doesn't break active gestures
}

#[test]
fn test_non_gesture_passes_through() {
    let registry = GestureRegistry::default();

    let msg = PublishMessage {
        address: "/test".to_string(),
        signal: Some(SignalType::Event),
        phase: None,
        id: None,
        value: Some(Value::Bool(true)),
        payload: None,
        samples: None,
        rate: None,
        timestamp: None,
        timeline: None,
    };

    match registry.process("session", &msg) {
        GestureResult::PassThrough => {}
        _ => panic!("Expected PassThrough"),
    }
}

#[test]
fn test_gesture_without_phase() {
    let registry = GestureRegistry::default();

    let msg = PublishMessage {
        address: "/test".to_string(),
        signal: Some(SignalType::Gesture),
        phase: None, // Missing phase
        id: Some(1),
        value: None,
        payload: None,
        samples: None,
        rate: None,
        timestamp: None,
        timeline: None,
    };

    match registry.process("session", &msg) {
        GestureResult::PassThrough => {}
        _ => panic!("Expected PassThrough for gesture without phase"),
    }
}

#[test]
fn test_gesture_without_id() {
    let registry = GestureRegistry::default();

    // Gesture without ID should use 0
    let msg = PublishMessage {
        address: "/test".to_string(),
        signal: Some(SignalType::Gesture),
        phase: Some(GesturePhase::Start),
        id: None, // No ID
        value: None,
        payload: None,
        samples: None,
        rate: None,
        timestamp: None,
        timeline: None,
    };

    match registry.process("session", &msg) {
        GestureResult::Forward(msgs) => {
            assert_eq!(msgs.len(), 1);
            assert_eq!(msgs[0].id, None); // ID is preserved as None
        }
        _ => panic!("Expected Forward"),
    }
}

#[test]
fn test_stress_many_gestures() {
    let registry = GestureRegistry::default();

    // Create 100 concurrent gestures, from four sessions
    for id in 0..100 {
        registry.process(
            &format!("s{}", id % 4),
            &make_gesture("/stress", id, GesturePhase::Start),
        );
        registry.process(
            &format!("s{}", id % 4),
            &make_gesture("/stress", id, GesturePhase::Move),
        );
    }

    assert_eq!(registry.active_count(), 100);

    // End all
    for id in 0..100 {
        registry.process(
            &format!("s{}", id % 4),
            &make_gesture("/stress", id, GesturePhase::End),
        );
    }

    assert_eq!(registry.active_count(), 0);
}

#[test]
fn test_rapid_move_updates() {
    let registry = GestureRegistry::default();

    registry.process("session", &make_gesture("/rapid", 1, GesturePhase::Start));

    // Send 1000 rapid moves
    for i in 0..1000 {
        let payload = Value::Map({
            let mut m = HashMap::new();
            m.insert("index".to_string(), Value::Int(i));
            m
        });
        registry.process(
            "session",
            &make_gesture_with_payload("/rapid", 1, GesturePhase::Move, payload),
        );
    }

    // Only last move should be buffered
    let end = make_gesture("/rapid", 1, GesturePhase::End);
    match registry.process("session", &end) {
        GestureResult::Forward(msgs) => {
            assert_eq!(msgs.len(), 2);
            // Last move should have index 999
            if let Some(Value::Map(map)) = msgs[0].payload.as_ref() {
                if let Some(Value::Int(idx)) = map.get("index") {
                    assert_eq!(*idx, 999);
                } else {
                    panic!("Expected index in payload");
                }
            } else {
                panic!("Expected Map payload");
            }
        }
        _ => panic!("Expected Forward"),
    }
}

#[test]
fn sessions_do_not_touch_each_others_gestures() {
    let registry = GestureRegistry::default();
    registry.process("a", &make_gesture("/touch", 1, GesturePhase::Start));
    registry.process("a", &make_gesture("/touch", 1, GesturePhase::Move));

    // Another session's End for the same address and id is its own.
    match registry.process("b", &make_gesture("/touch", 1, GesturePhase::End)) {
        GestureResult::Forward(msgs) => assert_eq!(msgs.len(), 1),
        other => panic!("expected Forward, got {:?}", other),
    }
    // And its Move is not buffered into a's gesture.
    assert!(matches!(
        registry.process("b", &make_gesture("/touch", 1, GesturePhase::Move)),
        GestureResult::Forward(_)
    ));
    match registry.process("a", &make_gesture("/touch", 1, GesturePhase::End)) {
        GestureResult::Forward(msgs) => assert_eq!(msgs.len(), 2, "a's move was lost"),
        other => panic!("expected Forward, got {:?}", other),
    }
    assert_eq!(registry.active_count(), 0);
}

#[test]
fn a_session_holds_at_most_its_limit_and_moves_past_it_are_forwarded() {
    let registry = GestureRegistry::default();
    for id in 0..MAX_GESTURES_PER_SESSION as u32 + 10 {
        registry.process("a", &make_gesture("/touch", id, GesturePhase::Start));
    }
    assert_eq!(registry.session_count("a"), MAX_GESTURES_PER_SESSION);
    assert_eq!(registry.active_count(), MAX_GESTURES_PER_SESSION);
    let past = MAX_GESTURES_PER_SESSION as u32 + 1;
    assert!(matches!(
        registry.process("a", &make_gesture("/touch", past, GesturePhase::Move)),
        GestureResult::Forward(_)
    ));
    // Restarting a registered gesture does not count it twice.
    registry.process("a", &make_gesture("/touch", 0, GesturePhase::Start));
    assert_eq!(registry.session_count("a"), MAX_GESTURES_PER_SESSION);
    // Another session still gets its own.
    registry.process("b", &make_gesture("/touch", 0, GesturePhase::Start));
    assert_eq!(registry.session_count("b"), 1);
}

#[test]
fn the_registry_holds_at_most_its_limit() {
    let registry = GestureRegistry::default();
    let sessions = MAX_GESTURES / MAX_GESTURES_PER_SESSION + 2;
    for session in 0..sessions {
        for id in 0..MAX_GESTURES_PER_SESSION as u32 {
            registry.process(
                &session.to_string(),
                &make_gesture("/touch", id, GesturePhase::Start),
            );
        }
    }
    assert_eq!(registry.active_count(), MAX_GESTURES);
}

#[test]
fn closed_sessions_lose_their_gestures() {
    let registry = GestureRegistry::default();
    registry.process("open", &make_gesture("/touch", 1, GesturePhase::Start));
    registry.process("closed", &make_gesture("/touch", 1, GesturePhase::Start));
    registry.process("closed", &make_gesture("/touch", 2, GesturePhase::Start));
    registry.retain(Duration::from_secs(300), |session| session == "open");
    assert_eq!(registry.active_count(), 1);
    assert_eq!(registry.session_count("closed"), 0);
    assert_eq!(registry.session_count("open"), 1);
}

#[test]
fn each_flush_sends_the_latest_move_of_a_moving_gesture() {
    // The router flushes once an interval. A gesture that keeps moving gets
    // its latest move sent at every flush, not only once it pauses (it was
    // a debounce: a 240 Hz pen sent nothing until it stopped).
    let registry = GestureRegistry::default();
    registry.process("s", &make_gesture("/touch", 1, GesturePhase::Start));
    for tick in 0..5i64 {
        for step in 0..4 {
            let position = Value::Int(tick * 4 + step);
            let moved = make_gesture_with_payload("/touch", 1, GesturePhase::Move, position);
            registry.process("s", &moved);
        }
        let flushed = registry.flush_stale();
        assert_eq!(flushed.len(), 1, "tick {tick}");
        assert_eq!(flushed[0].1.payload, Some(Value::Int(tick * 4 + 3)));
    }
    // Nothing new since the last flush.
    assert!(registry.flush_stale().is_empty());
}
