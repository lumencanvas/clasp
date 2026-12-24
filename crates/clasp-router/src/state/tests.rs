use super::*;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::thread;

#[test]
fn test_sharded_params_distinct_addresses() {
    // Many distinct addresses written concurrently must all land, and the
    // aggregate count across shards must equal the number written.
    let state = Arc::new(RouterState::new());
    const WRITERS: usize = 8;
    const PER_WRITER: usize = 500;

    let handles: Vec<_> = (0..WRITERS)
        .map(|w| {
            let state = Arc::clone(&state);
            thread::spawn(move || {
                for i in 0..PER_WRITER {
                    let addr = format!("/w{}/addr{}", w, i);
                    state
                        .set(
                            &addr,
                            Value::Int(i as i64),
                            &format!("session{}", w),
                            None,
                            false,
                            false,
                            None,
                        )
                        .unwrap();
                }
            })
        })
        .collect();
    for h in handles {
        h.join().unwrap();
    }

    assert_eq!(state.len(), WRITERS * PER_WRITER);
    // Spot-check values across the shard space.
    assert_eq!(state.get("/w0/addr0"), Some(Value::Int(0)));
    assert_eq!(state.get("/w7/addr499"), Some(Value::Int(499)));
    // A full snapshot must see every param regardless of shard.
    assert_eq!(state.full_snapshot().params.len(), WRITERS * PER_WRITER);
}

#[test]
fn test_sharded_params_same_address_lww() {
    // Concurrent writes to the SAME address (same shard) must serialize to
    // a consistent final state with a monotonic revision.
    let state = Arc::new(RouterState::new());
    let accepted = Arc::new(AtomicU64::new(0));
    const WRITERS: usize = 8;
    const PER_WRITER: usize = 200;

    let handles: Vec<_> = (0..WRITERS)
        .map(|w| {
            let state = Arc::clone(&state);
            let accepted = Arc::clone(&accepted);
            thread::spawn(move || {
                for i in 0..PER_WRITER {
                    // No optimistic lock: last-writer-wins. Tally accepted
                    // writes rather than assuming all succeed.
                    if state
                        .set(
                            "/contended",
                            Value::Int(i as i64),
                            &format!("session{}", w),
                            None,
                            false,
                            false,
                            None,
                        )
                        .is_ok()
                    {
                        accepted.fetch_add(1, Ordering::Relaxed);
                    }
                }
            })
        })
        .collect();
    for h in handles {
        h.join().unwrap();
    }

    // One address routes to one shard, so exactly one param exists, and its
    // revision must equal the number of accepted writes: no lost updates and
    // no double counting across the shard lock.
    assert_eq!(state.len(), 1);
    let st = state.get_state("/contended").unwrap();
    assert_eq!(st.revision, accepted.load(Ordering::Relaxed));
}

#[test]
fn test_basic_state() {
    let state = RouterState::new();

    state
        .set(
            "/test/value",
            Value::Float(0.5),
            &"session1".to_string(),
            None,
            false,
            false,
            None,
        )
        .unwrap();

    let value = state.get("/test/value").unwrap();
    assert_eq!(value, Value::Float(0.5));
}

#[test]
fn test_snapshot() {
    let state = RouterState::new();

    state
        .set(
            "/test/a",
            Value::Float(1.0),
            &"s1".to_string(),
            None,
            false,
            false,
            None,
        )
        .unwrap();
    state
        .set(
            "/test/b",
            Value::Float(2.0),
            &"s1".to_string(),
            None,
            false,
            false,
            None,
        )
        .unwrap();
    state
        .set(
            "/other/c",
            Value::Float(3.0),
            &"s1".to_string(),
            None,
            false,
            false,
            None,
        )
        .unwrap();

    let snapshot = state.snapshot("/test/**");
    assert_eq!(snapshot.params.len(), 2);
}

#[test]
fn test_register_signals() {
    use clasp_core::SignalType;

    let state = RouterState::new();

    let signals = vec![
        SignalDefinition {
            address: "/test/signal1".to_string(),
            signal_type: SignalType::Param,
            datatype: Some("float".to_string()),
            access: None,
            meta: None,
        },
        SignalDefinition {
            address: "/test/signal2".to_string(),
            signal_type: SignalType::Event,
            datatype: Some("bool".to_string()),
            access: None,
            meta: None,
        },
    ];

    assert!(state.register_signals(signals));
    assert_eq!(state.signal_count(), 2);

    let queried = state.query_signals("/test/**");
    assert_eq!(queried.len(), 2);
}

/// The registry holds at most `max_signals` addresses. An announcement
/// that would add more is refused whole; replacing what is held is not.
#[test]
fn announced_signals_stop_at_max_signals() {
    let state = RouterState::with_config(RouterStateConfig {
        param_config: StateStoreConfig::unlimited(),
        signal_ttl: None,
        max_signals: Some(2),
    });
    let signal = |address: &str, datatype: &str| SignalDefinition {
        address: address.to_string(),
        signal_type: clasp_core::SignalType::Param,
        datatype: Some(datatype.to_string()),
        access: None,
        meta: None,
    };
    let datatype = |address: &str| {
        state
            .query_signals(address)
            .first()
            .and_then(|s| s.datatype.clone())
    };

    assert!(state.register_signals(vec![signal("/a", "float"), signal("/b", "float")]));
    assert!(!state.register_signals(vec![signal("/c", "float")]));
    assert!(!state.register_signals(vec![signal("/a", "int"), signal("/c", "int")]));
    assert_eq!(
        datatype("/a").as_deref(),
        Some("float"),
        "none of it registered"
    );
    assert!(state.register_signals(vec![signal("/a", "int"), signal("/a", "bool")]));
    assert_eq!(datatype("/a").as_deref(), Some("bool"));
    assert_eq!(state.signal_count(), 2);
    assert!(state.query_signals("/c").is_empty());
}

#[test]
fn test_cleanup_stale_signals() {
    use clasp_core::SignalType;

    let config = RouterStateConfig {
        param_config: StateStoreConfig::unlimited(),
        signal_ttl: Some(Duration::from_millis(10)),
        max_signals: None,
    };
    let state = RouterState::with_config(config);

    let signals = vec![SignalDefinition {
        address: "/test/signal".to_string(),
        signal_type: SignalType::Param,
        datatype: Some("float".to_string()),
        access: None,
        meta: None,
    }];

    assert!(state.register_signals(signals));
    assert_eq!(state.signal_count(), 1);

    // Immediate cleanup should remove nothing
    let removed = state.cleanup_stale_signals(Duration::from_millis(10));
    assert_eq!(removed, 0);

    // Wait and cleanup
    std::thread::sleep(Duration::from_millis(15));
    let removed = state.cleanup_stale_signals(Duration::from_millis(10));
    assert_eq!(removed, 1);
    assert_eq!(state.signal_count(), 0);
}

#[test]
fn test_cleanup_stale_all() {
    use clasp_core::SignalType;

    let config = RouterStateConfig {
        param_config: StateStoreConfig::with_limits(1000, 1), // 1 second TTL
        signal_ttl: Some(Duration::from_millis(10)),
        max_signals: None,
    };
    let state = RouterState::with_config(config);

    // Add a param and signal
    state
        .set(
            "/test/param",
            Value::Float(1.0),
            &"s1".to_string(),
            None,
            false,
            false,
            None,
        )
        .unwrap();

    let signals = vec![SignalDefinition {
        address: "/test/signal".to_string(),
        signal_type: SignalType::Param,
        datatype: Some("float".to_string()),
        access: None,
        meta: None,
    }];
    assert!(state.register_signals(signals));

    assert_eq!(state.len(), 1);
    assert_eq!(state.signal_count(), 1);

    // Wait for signal TTL to expire
    std::thread::sleep(Duration::from_millis(15));
    let (params_removed, signals_removed) = state.cleanup_stale();

    // Signal should be removed, param should still be there (1 second TTL)
    assert_eq!(signals_removed, 1);
    assert_eq!(params_removed, 0);
    assert_eq!(state.signal_count(), 0);
    assert_eq!(state.len(), 1);
}
