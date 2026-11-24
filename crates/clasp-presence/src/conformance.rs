//! A reusable conformance suite for [`PresenceStore`] implementations.
//!
//! Every store (in-memory, Redis, NATS KV) must pass the same suite, so the
//! router can swap one for another without a behavior change. A backend
//! enables the `conformance` feature from its dev-dependencies and calls
//! [`run`] from a tokio test:
//!
//! ```ignore
//! let ttl = Duration::from_millis(500);
//! let store = MyStore::connect(url, ttl).await?;
//! clasp_presence::conformance::run(&store, ttl).await;
//! ```
//!
//! The suite panics with a descriptive message on the first violation. It
//! sleeps past the TTL a few times, so pick a short TTL (a few hundred
//! milliseconds, or the smallest the store supports): a run takes roughly
//! six TTLs.
//!
//! Every session id the suite touches starts with a prefix that is unique per
//! run, so reruns and parallel runs against one shared store do not collide.
//! The suite removes or lets expire everything it creates.

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::store::PresenceStore;

static RUN_COUNTER: AtomicU64 = AtomicU64::new(0);

/// A prefix unique to one suite run: a per-process counter, the process id,
/// the clock, and a randomly keyed hash, so neither two runs in one process
/// nor two processes started in the same instant can share it.
pub fn unique_prefix() -> String {
    let counter = RUN_COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let mut hasher = RandomState::new().build_hasher();
    hasher.write_u64(counter);
    hasher.write_u128(nanos);
    format!(
        "conf-{}-{}-{:x}-{:016x}",
        std::process::id(),
        counter,
        nanos,
        hasher.finish()
    )
}

/// Run the whole suite against `store` with a fresh [`unique_prefix`].
///
/// `ttl` is the TTL the store was configured with; the suite uses it to wait
/// past expiry.
pub async fn run<S: PresenceStore + ?Sized>(store: &S, ttl: Duration) {
    run_with_prefix(store, ttl, &unique_prefix()).await;
}

/// Run the whole suite, naming every session id under `prefix`. The caller is
/// responsible for the prefix being unique within the store.
pub async fn run_with_prefix<S: PresenceStore + ?Sized>(store: &S, ttl: Duration, prefix: &str) {
    assert!(
        !store.is_noop(),
        "the conformance suite needs a real store; is_noop() must be false"
    );
    let sid = |name: &str| format!("{prefix}/{name}");
    // Pod ids are opaque values, so they do not need to be unique per run.
    let pod_a = "pod-a";
    let pod_b = "pod-b";

    // A wait that is safely past the TTL, with slack for stores whose expiry
    // is not exact to the millisecond.
    let past_ttl = ttl + (ttl / 2).max(Duration::from_millis(250));

    // Register, then find.
    let s = sid("register-find");
    assert_eq!(
        store.find_pod(&s).await.expect("find_pod"),
        None,
        "a session that was never registered must not be found"
    );
    assert_eq!(
        store.register(&s, pod_a).await.expect("register"),
        None,
        "the first registration has no previous owner"
    );
    assert_eq!(
        store.find_pod(&s).await.expect("find_pod").as_deref(),
        Some(pod_a),
        "find_pod must return the registering pod"
    );
    assert_eq!(
        store.register(&s, pod_a).await.expect("register"),
        None,
        "re-registering under the same pod is not a change of owner"
    );

    // Takeover: newest registration wins and reports the pod it displaced.
    assert_eq!(
        store
            .register(&s, pod_b)
            .await
            .expect("register")
            .as_deref(),
        Some(pod_a),
        "a second pod's registration must return the first as previous owner"
    );
    assert_eq!(
        store.find_pod(&s).await.expect("find_pod").as_deref(),
        Some(pod_b),
        "after a takeover find_pod must return the new owner"
    );

    // Fenced unregister: the old pod cannot remove the new owner's entry.
    assert!(
        !store.unregister(&s, pod_a).await.expect("unregister"),
        "unregister by the old pod must return false"
    );
    assert_eq!(
        store.find_pod(&s).await.expect("find_pod").as_deref(),
        Some(pod_b),
        "unregister by the old pod must leave the new owner in place"
    );

    // Unregister by the owner removes.
    assert!(
        store.unregister(&s, pod_b).await.expect("unregister"),
        "unregister by the owner must return true"
    );
    assert_eq!(
        store.find_pod(&s).await.expect("find_pod"),
        None,
        "an unregistered session must not be found"
    );
    assert!(
        !store.unregister(&s, pod_b).await.expect("unregister"),
        "unregistering an absent session must return false"
    );

    // Heartbeat of nothing is a no-op.
    assert!(
        store
            .heartbeat(&[], pod_a)
            .await
            .expect("heartbeat")
            .is_empty(),
        "an empty heartbeat loses nothing"
    );

    // Heartbeat of an absent entry re-creates it.
    let healed = sid("heartbeat-recreates");
    assert!(
        store
            .heartbeat(std::slice::from_ref(&healed), pod_a)
            .await
            .expect("heartbeat")
            .is_empty(),
        "heartbeat of an absent entry must not report it lost"
    );
    assert_eq!(
        store.find_pod(&healed).await.expect("find_pod").as_deref(),
        Some(pod_a),
        "heartbeat of an absent entry must re-create it for the caller"
    );

    // Heartbeat of an entry owned by another pod reports it lost and does not
    // change the owner. Mixed in one call with an owned and an absent entry.
    let stolen = sid("heartbeat-lost");
    let fresh = sid("heartbeat-mixed-absent");
    store.register(&stolen, pod_a).await.expect("register");
    store.register(&stolen, pod_b).await.expect("register");
    let lost = store
        .heartbeat(&[healed.clone(), stolen.clone(), fresh.clone()], pod_a)
        .await
        .expect("heartbeat");
    assert_eq!(
        lost,
        vec![stolen.clone()],
        "heartbeat must return exactly the sessions another pod owns"
    );
    assert_eq!(
        store.find_pod(&stolen).await.expect("find_pod").as_deref(),
        Some(pod_b),
        "heartbeat must not change the owner of an entry another pod holds"
    );
    assert_eq!(
        store.find_pod(&fresh).await.expect("find_pod").as_deref(),
        Some(pod_a),
        "an absent entry is re-created even when another in the batch is lost"
    );

    // Odd characters round-trip in both session ids and pod ids.
    let odd_pod = "pod:1/zone a/\u{00fc}\u{00f1}\u{00ef}/\u{65e5}\u{672c}";
    let odd = sid("odd:colon/slash space/\u{00e9}\u{4e2d}\u{6587}*>.%");
    assert_eq!(store.register(&odd, odd_pod).await.expect("register"), None);
    assert_eq!(
        store.find_pod(&odd).await.expect("find_pod").as_deref(),
        Some(odd_pod),
        "a pod id with odd characters must round-trip unchanged"
    );
    assert_eq!(
        store
            .register(&odd, pod_a)
            .await
            .expect("register")
            .as_deref(),
        Some(odd_pod),
        "an odd pod id must come back unchanged as the previous owner"
    );
    assert_eq!(
        store
            .heartbeat(std::slice::from_ref(&odd), odd_pod)
            .await
            .expect("heartbeat"),
        vec![odd.clone()],
        "an odd session id must come back unchanged when reported lost"
    );
    assert!(
        !store.unregister(&odd, odd_pod).await.expect("unregister"),
        "the displaced odd pod must not be able to unregister"
    );
    assert!(store.unregister(&odd, pod_a).await.expect("unregister"));
    assert_eq!(store.find_pod(&odd).await.expect("find_pod"), None);

    // Remove the entries above while they are still live, so the fenced
    // delete is exercised once more and the TTL wait below starts clean.
    assert!(store.unregister(&healed, pod_a).await.expect("unregister"));
    assert!(store.unregister(&fresh, pod_a).await.expect("unregister"));
    assert!(store.unregister(&stolen, pod_b).await.expect("unregister"));

    // Heartbeat keeps an entry alive past the TTL, while an entry that is not
    // heartbeated expires within it. Both are registered at the same moment.
    let kept = sid("kept-alive");
    let dropped = sid("expires");
    store.register(&kept, pod_a).await.expect("register");
    store.register(&dropped, pod_a).await.expect("register");
    let step = ttl / 4;
    let mut waited = Duration::ZERO;
    while waited < past_ttl {
        tokio::time::sleep(step).await;
        waited += step;
        assert!(
            store
                .heartbeat(std::slice::from_ref(&kept), pod_a)
                .await
                .expect("heartbeat")
                .is_empty(),
            "heartbeat of an owned entry must not report it lost"
        );
    }
    assert_eq!(
        store.find_pod(&kept).await.expect("find_pod").as_deref(),
        Some(pod_a),
        "a heartbeated entry must outlive the TTL"
    );
    assert_eq!(
        store.find_pod(&dropped).await.expect("find_pod"),
        None,
        "an entry that is not heartbeated must expire within the TTL"
    );

    // An expired entry is absent for every operation: no previous owner on
    // register, nothing to unregister, and free for another pod's heartbeat.
    assert!(
        !store.unregister(&dropped, pod_a).await.expect("unregister"),
        "an expired entry cannot be unregistered"
    );
    assert_eq!(
        store.register(&dropped, pod_b).await.expect("register"),
        None,
        "an expired entry is not a previous owner"
    );
    assert!(store.unregister(&dropped, pod_b).await.expect("unregister"));

    // Remove the last live entry so a shared store is left as it was found.
    assert!(store.unregister(&kept, pod_a).await.expect("unregister"));
    for name in [&s, &healed, &stolen, &fresh, &odd, &kept, &dropped] {
        assert_eq!(
            store.find_pod(name).await.expect("find_pod"),
            None,
            "the suite must leave no entry behind"
        );
    }
}
