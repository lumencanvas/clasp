//! Direct unit tests for the no-op and in-memory stores.

use std::sync::Arc;
use std::time::Duration;

use clasp_presence::{
    InMemoryPresence, NoopPresence, PresenceError, PresenceStore, DEFAULT_HEARTBEAT_INTERVAL,
    DEFAULT_PRESENCE_TTL,
};

#[tokio::test]
async fn noop_records_nothing() {
    let store = NoopPresence;
    assert!(store.is_noop());
    assert_eq!(store.register("s1", "pod-a").await.unwrap(), None);
    assert_eq!(store.register("s1", "pod-b").await.unwrap(), None);
    assert_eq!(store.find_pod("s1").await.unwrap(), None);
    assert!(store
        .heartbeat(&["s1".to_string(), "s2".to_string()], "pod-a")
        .await
        .unwrap()
        .is_empty());
    assert_eq!(store.find_pod("s2").await.unwrap(), None);
    assert!(!store.unregister("s1", "pod-b").await.unwrap());
}

#[tokio::test]
async fn noop_is_usable_as_a_trait_object() {
    let store: Arc<dyn PresenceStore> = Arc::new(NoopPresence);
    assert!(store.is_noop());
    assert_eq!(store.find_pod("anything").await.unwrap(), None);
}

#[test]
fn in_memory_is_not_noop() {
    assert!(!InMemoryPresence::new(Duration::from_secs(1)).is_noop());
    assert_eq!(InMemoryPresence::default().ttl(), DEFAULT_PRESENCE_TTL);
}

#[test]
fn heartbeat_interval_leaves_room_for_a_missed_beat() {
    assert!(DEFAULT_HEARTBEAT_INTERVAL * 2 <= DEFAULT_PRESENCE_TTL);
}

#[tokio::test]
async fn in_memory_len_counts_live_entries_only() {
    let store = InMemoryPresence::new(Duration::from_secs(60));
    assert!(store.is_empty());
    store.register("s1", "pod-a").await.unwrap();
    store.register("s2", "pod-a").await.unwrap();
    assert_eq!(store.len(), 2);
    assert!(store.expire_now("s1"));
    assert!(!store.expire_now("s1"), "already expired");
    assert!(!store.expire_now("never"));
    assert_eq!(store.len(), 1);
    assert_eq!(store.find_pod("s1").await.unwrap(), None);
    assert_eq!(
        store.find_pod("s2").await.unwrap().as_deref(),
        Some("pod-a")
    );
}

#[tokio::test]
async fn in_memory_expired_entry_is_absent_everywhere() {
    let ttl = Duration::from_millis(40);
    let store = InMemoryPresence::new(ttl);
    store.register("s1", "pod-a").await.unwrap();
    std::thread::sleep(ttl + Duration::from_millis(40));
    assert_eq!(store.len(), 0, "len must not count an expired entry");
    // Another pod's heartbeat takes an expired entry instead of losing it.
    assert!(store
        .heartbeat(&["s1".to_string()], "pod-b")
        .await
        .unwrap()
        .is_empty());
    assert_eq!(
        store.find_pod("s1").await.unwrap().as_deref(),
        Some("pod-b")
    );

    store.register("s2", "pod-a").await.unwrap();
    std::thread::sleep(ttl + Duration::from_millis(40));
    assert_eq!(store.register("s2", "pod-b").await.unwrap(), None);
    store.register("s3", "pod-a").await.unwrap();
    std::thread::sleep(ttl + Duration::from_millis(40));
    assert!(!store.unregister("s3", "pod-a").await.unwrap());
}

#[tokio::test]
async fn in_memory_is_shared_through_an_arc() {
    let store = Arc::new(InMemoryPresence::new(Duration::from_secs(60)));
    let pod_a: Arc<dyn PresenceStore> = store.clone();
    let pod_b: Arc<dyn PresenceStore> = store.clone();
    pod_a.register("s1", "pod-a").await.unwrap();
    assert_eq!(
        pod_b.find_pod("s1").await.unwrap().as_deref(),
        Some("pod-a")
    );
    assert_eq!(
        pod_b.register("s1", "pod-b").await.unwrap().as_deref(),
        Some("pod-a")
    );
    assert_eq!(
        pod_a.heartbeat(&["s1".to_string()], "pod-a").await.unwrap(),
        vec!["s1".to_string()]
    );
    assert_eq!(store.len(), 1);
}

#[test]
fn errors_display_their_cause() {
    assert_eq!(
        PresenceError::Backend("connection refused".into()).to_string(),
        "presence backend error: connection refused"
    );
    assert_eq!(
        PresenceError::Timeout("register".into()).to_string(),
        "presence operation timed out: register"
    );
}
