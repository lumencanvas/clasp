//! Tests for the parameter state store (`state.rs`).

use super::*;

#[test]
fn test_basic_update() {
    let mut state = ParamState::new(Value::Float(0.5), "session1".to_string());

    let result = state.try_update(Value::Float(0.75), "session2", None, false, false, None);

    assert!(result.is_ok());
    assert_eq!(state.revision, 2);
    assert_eq!(state.value, Value::Float(0.75));
    assert_eq!(state.writer, "session2");
}

#[test]
fn test_revision_conflict() {
    let mut state = ParamState::new(Value::Float(0.5), "session1".to_string());

    let result = state.try_update(
        Value::Float(0.75),
        "session2",
        Some(999), // Wrong revision
        false,
        false,
        None,
    );

    assert!(matches!(result, Err(UpdateError::RevisionConflict { .. })));
}

#[test]
fn test_locking() {
    let mut state = ParamState::new(Value::Float(0.5), "session1".to_string());

    // Session 1 takes lock
    let result = state.try_update(
        Value::Float(0.6),
        "session1",
        None,
        true, // Request lock
        false,
        None,
    );
    assert!(result.is_ok());
    assert_eq!(state.lock_holder, Some("session1".to_string()));

    // Session 2 tries to update - should fail
    let result = state.try_update(Value::Float(0.7), "session2", None, false, false, None);
    assert!(matches!(result, Err(UpdateError::LockHeld { .. })));

    // Session 1 can still update
    let result = state.try_update(Value::Float(0.8), "session1", None, false, false, None);
    assert!(result.is_ok());
}

/// Only the holder releases a lock: another session's SET with `unlock`
/// is refused like any other write to the locked param.
#[test]
fn an_unlock_from_another_session_is_refused() {
    let mut state = ParamState::new(Value::Int(0), "holder".to_string());
    state
        .try_update(Value::Int(1), "holder", None, true, false, None)
        .unwrap();
    let result = state.try_update(Value::Int(2), "other", None, false, true, None);
    assert!(
        matches!(result, Err(UpdateError::LockHeld { .. })),
        "{result:?}"
    );
    assert_eq!(state.value, Value::Int(1));
    assert_eq!(state.lock_holder.as_deref(), Some("holder"));

    state
        .try_update(Value::Int(3), "holder", None, false, true, None)
        .unwrap();
    assert_eq!(state.lock_holder, None);
    state
        .try_update(Value::Int(4), "other", None, false, false, None)
        .unwrap();
}

#[test]
fn test_max_strategy() {
    let mut state = ParamState::new(Value::Float(0.5), "session1".to_string())
        .with_strategy(ConflictStrategy::Max);

    // Higher value wins
    let result = state.try_update(Value::Float(0.8), "session2", None, false, false, None);
    assert!(result.is_ok());
    assert_eq!(state.value, Value::Float(0.8));

    // Lower value rejected
    let result = state.try_update(Value::Float(0.3), "session3", None, false, false, None);
    assert!(matches!(result, Err(UpdateError::ConflictRejected)));
    assert_eq!(state.value, Value::Float(0.8)); // Unchanged
}

#[test]
fn test_state_store() {
    let mut store = StateStore::new();

    store
        .set("/test/a", Value::Float(1.0), "s1", None, false, false, None)
        .unwrap();
    store
        .set("/test/b", Value::Float(2.0), "s1", None, false, false, None)
        .unwrap();
    store
        .set(
            "/other/c",
            Value::Float(3.0),
            "s1",
            None,
            false,
            false,
            None,
        )
        .unwrap();

    assert_eq!(store.len(), 3);

    let matching = store.get_matching("/test/*");
    assert_eq!(matching.len(), 2);
}

#[test]
fn test_state_store_capacity_reject() {
    let config = StateStoreConfig {
        max_params: Some(2),
        max_bytes: None,
        param_ttl: None,
        eviction: EvictionStrategy::RejectNew,
    };
    let mut store = StateStore::with_config(config);

    store
        .set("/test/a", Value::Float(1.0), "s1", None, false, false, None)
        .unwrap();
    store
        .set("/test/b", Value::Float(2.0), "s1", None, false, false, None)
        .unwrap();

    // Third should fail
    let result = store.set("/test/c", Value::Float(3.0), "s1", None, false, false, None);
    assert!(matches!(result, Err(UpdateError::AtCapacity)));
    assert_eq!(store.len(), 2);

    // Updating existing should still work
    store
        .set("/test/a", Value::Float(1.5), "s1", None, false, false, None)
        .unwrap();
    assert_eq!(store.get_value("/test/a"), Some(&Value::Float(1.5)));
}

#[test]
fn test_state_store_capacity_lru_eviction() {
    let config = StateStoreConfig {
        max_params: Some(2),
        max_bytes: None,
        param_ttl: None,
        eviction: EvictionStrategy::Lru,
    };
    let mut store = StateStore::with_config(config);

    store
        .set("/test/a", Value::Float(1.0), "s1", None, false, false, None)
        .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(1));
    store
        .set("/test/b", Value::Float(2.0), "s1", None, false, false, None)
        .unwrap();

    // Access /test/a to make it more recent
    std::thread::sleep(std::time::Duration::from_millis(1));
    store.get_mut("/test/a");

    // Third should evict /test/b (least recently accessed)
    store
        .set("/test/c", Value::Float(3.0), "s1", None, false, false, None)
        .unwrap();

    assert_eq!(store.len(), 2);
    assert!(store.get("/test/a").is_some());
    assert!(store.get("/test/b").is_none()); // Evicted
    assert!(store.get("/test/c").is_some());
}

#[test]
fn test_state_store_capacity_oldest_eviction() {
    let config = StateStoreConfig {
        max_params: Some(2),
        max_bytes: None,
        param_ttl: None,
        eviction: EvictionStrategy::OldestFirst,
    };
    let mut store = StateStore::with_config(config);

    store
        .set("/test/a", Value::Float(1.0), "s1", None, false, false, None)
        .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(1));
    store
        .set("/test/b", Value::Float(2.0), "s1", None, false, false, None)
        .unwrap();

    // Third should evict /test/a (oldest)
    store
        .set("/test/c", Value::Float(3.0), "s1", None, false, false, None)
        .unwrap();

    assert_eq!(store.len(), 2);
    assert!(store.get("/test/a").is_none()); // Evicted
    assert!(store.get("/test/b").is_some());
    assert!(store.get("/test/c").is_some());
}

#[test]
fn test_state_store_cleanup_stale() {
    let mut store = StateStore::new();

    store
        .set("/test/a", Value::Float(1.0), "s1", None, false, false, None)
        .unwrap();
    store
        .set("/test/b", Value::Float(2.0), "s1", None, false, false, None)
        .unwrap();

    // Sleep a bit, then access /test/a
    std::thread::sleep(std::time::Duration::from_millis(10));
    store.get_mut("/test/a");

    // Cleanup with a very short TTL - should remove /test/b but not /test/a
    let removed = store.cleanup_stale(Duration::from_millis(5));
    assert_eq!(removed, 1);
    assert!(store.get("/test/a").is_some());
    assert!(store.get("/test/b").is_none());
}

#[test]
fn test_state_store_cleanup_stale_with_config() {
    let config = StateStoreConfig {
        max_params: None,
        max_bytes: None,
        param_ttl: Some(Duration::from_millis(5)),
        eviction: EvictionStrategy::Lru,
    };
    let mut store = StateStore::with_config(config);

    store
        .set("/test/a", Value::Float(1.0), "s1", None, false, false, None)
        .unwrap();

    // Immediate cleanup should remove nothing
    let removed = store.cleanup_stale_with_config();
    assert_eq!(removed, 0);

    // Wait and cleanup
    std::thread::sleep(std::time::Duration::from_millis(10));
    let removed = store.cleanup_stale_with_config();
    assert_eq!(removed, 1);
    assert!(store.is_empty());
}

#[test]
fn test_last_accessed_tracking() {
    let mut state = ParamState::new(Value::Float(0.5), "session1".to_string());
    let initial_accessed = state.last_accessed;

    std::thread::sleep(std::time::Duration::from_millis(1));
    state.touch();

    assert!(state.last_accessed > initial_accessed);
}

#[test]
fn apply_remote_adopts_strictly_newer_revision() {
    // Local first write yields revision 1.
    let mut state = ParamState::new(Value::Float(0.1), "local".to_string());
    assert_eq!(state.revision, 1);

    // A strictly newer remote revision is adopted verbatim (not incremented).
    assert!(state.apply_remote(Value::Float(0.9), 5, Some("pod-b"), "remote", None));
    assert_eq!(state.revision, 5);
    assert_eq!(state.value, Value::Float(0.9));
    assert_eq!(state.writer, "remote");
}

#[test]
fn apply_remote_ignores_stale_or_equal_revision() {
    let mut state = ParamState::new(Value::Float(0.1), "local".to_string());
    state
        .try_update(Value::Float(0.2), "local", None, false, false, None)
        .unwrap();
    assert_eq!(state.revision, 2);

    // Equal revision: ignored (no overwrite, never goes backwards).
    assert!(!state.apply_remote(Value::Float(9.9), 2, None, "remote", None));
    assert_eq!(state.value, Value::Float(0.2));
    assert_eq!(state.revision, 2);

    // Older revision: ignored.
    assert!(!state.apply_remote(Value::Float(9.9), 1, Some("pod-z"), "remote", None));
    assert_eq!(state.value, Value::Float(0.2));
    assert_eq!(state.revision, 2);
}

#[test]
fn apply_remote_bypasses_local_lock() {
    let mut state = ParamState::new(Value::Float(0.1), "owner".to_string());
    state.lock_holder = Some("owner".to_string());

    // A strictly newer remote write applies despite the local lock, and
    // leaves the local lock holder untouched (locks are not cross-node).
    assert!(state.apply_remote(Value::Float(0.5), 7, Some("pod-b"), "remote", None));
    assert_eq!(state.value, Value::Float(0.5));
    assert_eq!(state.lock_holder.as_deref(), Some("owner"));
}

#[test]
fn store_apply_remote_creates_absent_param_at_revision() {
    let mut store = StateStore::new();
    assert!(store.apply_remote("/r/x", Value::Int(3), 4, Some("pod-b"), "remote", None));
    let state = store.get("/r/x").unwrap();
    assert_eq!(state.revision, 4);
    assert_eq!(state.value, Value::Int(3));

    // A stale remote write to an existing param is rejected.
    assert!(!store.apply_remote("/r/x", Value::Int(99), 2, None, "remote", None));
    assert_eq!(store.get("/r/x").unwrap().value, Value::Int(3));
}

// Cluster revision mode

/// A clock the test steps by hand.
fn manual_clock(start: u64) -> (Arc<std::sync::atomic::AtomicU64>, RevisionClockFn) {
    let now = Arc::new(std::sync::atomic::AtomicU64::new(start));
    let handle = Arc::clone(&now);
    let clock: RevisionClockFn = Arc::new(move || handle.load(std::sync::atomic::Ordering::SeqCst));
    (now, clock)
}

fn cluster_store(origin: &str, start: u64) -> (Arc<std::sync::atomic::AtomicU64>, StateStore) {
    let (now, clock) = manual_clock(start);
    let mut store = StateStore::new();
    store.set_cluster_revisions(Some(ClusterRevisions::with_clock(origin, clock)));
    (now, store)
}

fn set(store: &mut StateStore, address: &str, value: i64) -> u64 {
    store
        .set(address, Value::Int(value), "s1", None, false, false, None)
        .unwrap()
}

#[test]
fn default_mode_mints_one_two_three_and_no_origin() {
    let mut store = StateStore::new();
    assert!(store.cluster_revisions().is_none());
    assert_eq!(set(&mut store, "/d/x", 1), 1);
    assert_eq!(set(&mut store, "/d/x", 2), 2);
    assert_eq!(set(&mut store, "/d/x", 3), 3);
    assert_eq!(store.get("/d/x").unwrap().origin, None);
}

#[test]
fn cluster_mint_follows_the_wall_clock_for_a_new_param() {
    let (_now, mut store) = cluster_store("pod-a", 1_700_000_000_000_000);
    assert_eq!(set(&mut store, "/c/x", 1), 1_700_000_000_000_000);
    let state = store.get("/c/x").unwrap();
    assert_eq!(state.revision, 1_700_000_000_000_000);
    assert_eq!(state.origin.as_deref(), Some("pod-a"));
}

#[test]
fn cluster_mint_is_strictly_monotonic_when_the_clock_stands_still_or_steps_back() {
    let (now, mut store) = cluster_store("pod-a", 1_000);
    assert_eq!(set(&mut store, "/c/x", 1), 1_000);
    // Same instant: still strictly forward.
    assert_eq!(set(&mut store, "/c/x", 2), 1_001);
    // The clock steps back: the revision does not.
    now.store(10, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(set(&mut store, "/c/x", 3), 1_002);
    // The clock moves ahead: the revision jumps to it.
    now.store(5_000, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(set(&mut store, "/c/x", 4), 5_000);
}

#[test]
fn cluster_mint_respects_a_higher_stored_revision() {
    // A remote node with a faster clock wrote revision 9_000. This node's
    // clock says 1_000; its next write must still land above 9_000.
    let (_now, mut store) = cluster_store("pod-a", 1_000);
    assert!(store.apply_remote("/c/x", Value::Int(7), 9_000, Some("pod-b"), "remote", None));
    assert_eq!(set(&mut store, "/c/x", 8), 9_001);
    let state = store.get("/c/x").unwrap();
    assert_eq!(
        state.origin.as_deref(),
        Some("pod-a"),
        "local write restamps the origin"
    );
}

#[test]
fn cluster_mode_keeps_optimistic_locking() {
    let (_now, mut store) = cluster_store("pod-a", 1_000);
    let rev = set(&mut store, "/c/x", 1);
    // A stale expected revision is refused.
    let stale = store.set(
        "/c/x",
        Value::Int(2),
        "s1",
        Some(rev - 1),
        false,
        false,
        None,
    );
    assert!(matches!(stale, Err(UpdateError::RevisionConflict { .. })));
    // The observed revision is accepted.
    let next = store
        .set("/c/x", Value::Int(2), "s1", Some(rev), false, false, None)
        .unwrap();
    assert_eq!(next, rev + 1);
}

#[test]
fn a_node_with_no_history_outranks_a_long_local_history_elsewhere() {
    // Pod A wrote fifty times; pod B has never seen the address.
    let (now_a, mut a) = cluster_store("pod-a", 1_000_000);
    let mut last = 0;
    for i in 0..50 {
        now_a.fetch_add(10, std::sync::atomic::Ordering::SeqCst);
        last = set(&mut a, "/m/x", i);
    }
    let (_now_b, mut b) = cluster_store("pod-b", 1_000_000 + 10_000);
    let rev_b = set(&mut b, "/m/x", 999);
    assert!(rev_b > last, "B's first write must outrank A's fiftieth");
    assert!(a.apply_remote(
        "/m/x",
        Value::Int(999),
        rev_b,
        Some("pod-b"),
        "remote",
        None
    ));
    assert_eq!(a.get("/m/x").unwrap().value, Value::Int(999));
}

#[test]
fn apply_remote_breaks_an_equal_revision_tie_by_origin() {
    let (_now, mut a) = cluster_store("pod-a", 500);
    let (_now, mut b) = cluster_store("pod-b", 500);
    assert_eq!(set(&mut a, "/t/x", 1), 500);
    assert_eq!(set(&mut b, "/t/x", 2), 500);

    // Each receives the other's write. The higher origin wins on both.
    assert!(a.apply_remote("/t/x", Value::Int(2), 500, Some("pod-b"), "remote", None));
    assert!(!b.apply_remote("/t/x", Value::Int(1), 500, Some("pod-a"), "remote", None));
    for store in [&a, &b] {
        let state = store.get("/t/x").unwrap();
        assert_eq!(state.value, Value::Int(2));
        assert_eq!(state.revision, 500);
        assert_eq!(state.origin.as_deref(), Some("pod-b"));
    }
}

/// One hostile or buggy frame at u64::MAX used to be applied everywhere,
/// after which every local mint saturated at u64::MAX and ordering fell to
/// the origin alone: a pod whose id sorted lower kept its own writes while
/// every other pod rejected them, so the address diverged for good.
#[test]
fn a_revision_above_the_ceiling_is_rejected_and_pods_keep_converging() {
    let (_now, mut a) = cluster_store("pod-a", 500);
    let (_now, mut z) = cluster_store("pod-z", 500);
    for store in [&mut a, &mut z] {
        assert!(!store.apply_remote(
            "/t/x",
            Value::Int(9),
            u64::MAX,
            Some("pod-m"),
            "remote",
            None
        ));
        assert!(!store.apply_remote(
            "/t/x",
            Value::Int(9),
            MAX_REVISION + 1,
            Some("pod-m"),
            "remote",
            None
        ));
        assert!(store.get("/t/x").is_none(), "nothing was created");
    }

    let rev = set(&mut a, "/t/x", 1);
    assert!(rev <= MAX_REVISION);
    assert!(z.apply_remote("/t/x", Value::Int(1), rev, Some("pod-a"), "remote", None));
    assert_eq!(z.get("/t/x").unwrap().value, Value::Int(1));

    let mut state = ParamState::new(Value::Int(1), "w".to_string());
    assert!(!state.apply_remote(Value::Int(2), u64::MAX, Some("pod-m"), "remote", None));
    assert_eq!(state.value, Value::Int(1));
}

#[test]
fn mint_never_exceeds_the_ceiling() {
    let cluster = ClusterRevisions::with_clock("pod-a", Arc::new(|| u64::MAX - 5));
    assert_eq!(cluster.mint(0), MAX_REVISION);
    assert_eq!(cluster.mint(u64::MAX), MAX_REVISION);
    let real = ClusterRevisions::new("pod-a");
    let minted = real.mint(0);
    assert!(minted > 1_700_000_000_000_000 && minted < MAX_REVISION);
}

#[test]
fn apply_remote_equal_revision_and_origin_is_a_duplicate() {
    let mut state = ParamState::new(Value::Int(1), "w".to_string());
    assert!(state.apply_remote(Value::Int(2), 9, Some("pod-b"), "remote", None));
    // The same write again, even carrying a different value, is a no-op.
    assert!(!state.apply_remote(Value::Int(3), 9, Some("pod-b"), "remote", None));
    assert_eq!(state.value, Value::Int(2));
    assert_eq!(state.revision, 9);
}

#[test]
fn apply_remote_lower_revision_loses_whatever_its_origin() {
    let mut state = ParamState::new(Value::Int(1), "w".to_string());
    assert!(state.apply_remote(Value::Int(2), 9, Some("pod-a"), "remote", None));
    assert!(!state.apply_remote(Value::Int(3), 8, Some("pod-z"), "remote", None));
    assert_eq!(state.value, Value::Int(2));
    assert_eq!(state.origin.as_deref(), Some("pod-a"));
}

#[test]
fn apply_remote_missing_local_origin_sorts_lowest() {
    // A param written before cluster mode has no origin. An equal revision
    // that carries one wins; one that carries none is a duplicate.
    let mut state = ParamState::new(Value::Int(1), "w".to_string());
    assert_eq!((state.revision, state.origin.clone()), (1, None));
    assert!(!state.apply_remote(Value::Int(5), 1, None, "remote", None));
    assert!(state.apply_remote(Value::Int(2), 1, Some("pod-a"), "remote", None));
    assert_eq!(state.value, Value::Int(2));
    assert_eq!(state.origin.as_deref(), Some("pod-a"));
}

#[test]
fn apply_remote_tiebreak_leaves_the_lock_holder_untouched() {
    let (_now, mut store) = cluster_store("pod-a", 500);
    store
        .set("/l/x", Value::Int(1), "owner", None, true, false, None)
        .unwrap();
    // Equal revision, higher origin: applies, and the lock stays.
    assert!(store.apply_remote("/l/x", Value::Int(2), 500, Some("pod-b"), "remote", None));
    let state = store.get("/l/x").unwrap();
    assert_eq!(state.value, Value::Int(2));
    assert_eq!(state.lock_holder.as_deref(), Some("owner"));
    // Equal revision, lower origin: does not apply, and the lock stays.
    assert!(!store.apply_remote("/l/x", Value::Int(3), 500, Some("pod-a"), "remote", None));
    assert_eq!(
        store.get("/l/x").unwrap().lock_holder.as_deref(),
        Some("owner")
    );
}

#[test]
fn store_apply_remote_records_the_origin_of_a_new_param() {
    let mut store = StateStore::new();
    assert!(store.apply_remote("/n/x", Value::Int(1), 7, Some("pod-b"), "remote", None));
    assert_eq!(store.get("/n/x").unwrap().origin.as_deref(), Some("pod-b"));
}

/// A clock that steps back (an NTP correction, a VM restore) must not make
/// the router refuse its own writes: they arrive one at a time, so the last
/// to arrive is the last write. Before, every write was refused until the
/// clock passed the stored timestamp again.
#[test]
fn a_clock_stepping_back_does_not_refuse_writes() {
    let mut state = ParamState::new(Value::Int(0), "a".to_string());
    // Written while the clock was 30 s ahead.
    state.timestamp += 30_000_000;
    let ahead = state.timestamp;

    let result = state.try_update(Value::Int(1), "a", None, false, false, None);

    assert!(matches!(result, Ok(2)), "{result:?}");
    assert_eq!(state.value, Value::Int(1));
    // The stored time does not go back, so a TTL is never cut short.
    assert!(state.timestamp >= ahead);
}
