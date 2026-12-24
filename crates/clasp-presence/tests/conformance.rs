//! Runs the shared conformance suite against the in-memory store.
#![cfg(feature = "conformance")]

use std::sync::Arc;
use std::time::Duration;

use clasp_presence::{conformance, InMemoryPresence, PresenceStore};

const TTL: Duration = Duration::from_millis(300);

#[tokio::test]
async fn in_memory_passes_conformance() {
    let store = InMemoryPresence::new(TTL);
    conformance::run(&store, TTL).await;
    assert!(store.is_empty(), "the suite must clean up after itself");
}

#[tokio::test]
async fn conformance_runs_through_a_trait_object() {
    let store: Arc<dyn PresenceStore> = Arc::new(InMemoryPresence::new(TTL));
    conformance::run(store.as_ref(), TTL).await;
}

#[tokio::test]
async fn two_runs_share_one_store_without_colliding() {
    let store = InMemoryPresence::new(TTL);
    tokio::join!(conformance::run(&store, TTL), conformance::run(&store, TTL));
    assert!(store.is_empty());
}

#[test]
fn unique_prefixes_differ() {
    let a = conformance::unique_prefix();
    let b = conformance::unique_prefix();
    assert_ne!(a, b);
}

#[tokio::test]
#[should_panic(expected = "needs a real store")]
async fn conformance_rejects_the_noop_store() {
    conformance::run(&clasp_presence::NoopPresence, TTL).await;
}
