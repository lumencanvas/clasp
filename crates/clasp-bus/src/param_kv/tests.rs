//! The param buckets against a real NATS server with JetStream (2.11 or
//! later, for per-key TTLs). Ignored by default. To run:
//!
//! ```bash
//! nats-server -js
//! cargo test -p clasp-bus --features nats param_kv -- --ignored
//! ```
//!
//! `TEST_NATS_URL` overrides the default `nats://localhost:4222`.

use super::*;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

fn nats_url() -> String {
    std::env::var("TEST_NATS_URL").unwrap_or_else(|_| "nats://localhost:4222".to_string())
}

/// Buckets of their own, in memory, removed on drop.
struct TestKv {
    kv: ParamKv,
    client: async_nats::Client,
    config: ParamKvConfig,
}

impl TestKv {
    async fn open() -> Self {
        static N: AtomicU32 = AtomicU32::new(0);
        let prefix = format!(
            "clasp-params-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        );
        let client = async_nats::connect(nats_url()).await.expect("NATS");
        let config = ParamKvConfig {
            prefix,
            memory: true,
            ..Default::default()
        };
        let kv = ParamKv::open(client.clone(), config.clone())
            .await
            .expect("buckets");
        Self { kv, client, config }
    }

    /// Open the same buckets again, as another pod starting does.
    async fn reopen(&self) -> ParamKv {
        ParamKv::open(self.client.clone(), self.config.clone())
            .await
            .expect("buckets again")
    }

    /// The stream behind bucket `i`.
    async fn stream(&self, i: usize) -> jetstream::stream::Stream {
        let name = self.kv.bucket_names().nth(i).unwrap();
        jetstream::new(self.client.clone())
            .get_stream(format!("KV_{name}"))
            .await
            .expect("bucket stream")
    }

    async fn remove(self) {
        let context = jetstream::new(self.client.clone());
        for name in self.kv.bucket_names() {
            let _ = context.delete_key_value(name).await;
        }
    }
}

fn value(revision: u64, origin: &str, frame: &'static [u8]) -> KvValue {
    KvValue {
        revision,
        origin: origin.to_string(),
        frame: Bytes::from_static(frame),
        lock: None,
    }
}

#[tokio::test]
#[ignore = "needs a NATS server with JetStream"]
async fn a_put_reads_back_and_an_older_put_leaves_the_newer() {
    let t = TestKv::open().await;
    let first = value(10, "pod-a", b"ten");
    assert_eq!(
        t.kv.put_if_newer("/room/x", &first, None).await.unwrap(),
        PutOutcome::Stored
    );
    assert_eq!(t.kv.get("/room/x").await.unwrap(), Some(first.clone()));

    // Older: refused, and the stored value comes back.
    let older = value(5, "pod-b", b"five");
    assert_eq!(
        t.kv.put_if_newer("/room/x", &older, None).await.unwrap(),
        PutOutcome::Newer(first.clone())
    );
    // The same value again: nothing to do.
    assert_eq!(
        t.kv.put_if_newer("/room/x", &first, None).await.unwrap(),
        PutOutcome::Stored
    );
    // The same revision from a higher origin wins.
    let tie = value(10, "pod-b", b"tie");
    assert_eq!(
        t.kv.put_if_newer("/room/x", &tie, None).await.unwrap(),
        PutOutcome::Stored
    );
    assert_eq!(t.kv.get("/room/x").await.unwrap(), Some(tie));
    assert_eq!(t.kv.get("/room/none").await.unwrap(), None);
    t.remove().await;
}

/// Writers racing on one key: whatever the interleaving, the highest
/// revision is what stays.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a NATS server with JetStream"]
async fn racing_writers_leave_the_highest_revision() {
    let t = TestKv::open().await;
    let kv = Arc::new(t.kv);
    let mut tasks = Vec::new();
    for writer in 0..8u64 {
        let kv = Arc::clone(&kv);
        tasks.push(tokio::spawn(async move {
            for i in 0..10u64 {
                let revision = i * 8 + writer + 1;
                let v = KvValue {
                    revision,
                    origin: format!("pod-{writer}"),
                    frame: Bytes::from(revision.to_be_bytes().to_vec()),
                    lock: None,
                };
                // A lost race is an error only after several in a row.
                let _ = kv.put_if_newer("/race/x", &v, None).await;
            }
        }));
    }
    for task in tasks {
        task.await.unwrap();
    }
    let stored = kv.get("/race/x").await.unwrap().expect("a value");
    assert_eq!(stored.revision, 80);
    let t = TestKv {
        kv: Arc::into_inner(kv).expect("tasks are done"),
        client: t.client,
        config: t.config,
    };
    t.remove().await;
}

#[tokio::test]
#[ignore = "needs a NATS server with JetStream"]
async fn a_scan_returns_what_a_held_subject_covers() {
    let t = TestKv::open().await;
    for (address, revision) in [
        ("/room/1", 1),
        ("/room/2/x", 2),
        ("/other/1", 3),
        ("/a b/c", 4),
    ] {
        let v = KvValue {
            revision,
            origin: "pod".into(),
            frame: Bytes::from(address.as_bytes().to_vec()),
            lock: None,
        };
        t.kv.put_if_newer(address, &v, None).await.unwrap();
    }
    let revisions = |values: Vec<KvValue>| {
        let mut r: Vec<u64> = values.iter().map(|v| v.revision).collect();
        r.sort();
        r
    };
    assert_eq!(revisions(t.kv.scan("room.>").await.values), vec![1, 2]);
    assert_eq!(revisions(t.kv.scan("room.*").await.values), vec![1]);
    assert_eq!(revisions(t.kv.scan(">").await.values), vec![1, 2, 3, 4]);
    assert_eq!(revisions(t.kv.scan("*.1").await.values), vec![1, 3]);
    let filter = kv_filter("clasp", "clasp.a%20b.*").unwrap();
    assert_eq!(revisions(t.kv.scan(&filter).await.values), vec![4]);
    assert!(t.kv.scan("nothing.>").await.values.is_empty());
    t.remove().await;
}

/// A value written with a TTL is gone once it runs out, to a read and to
/// a scan, without anyone deleting it.
#[tokio::test]
#[ignore = "needs a NATS server with JetStream"]
async fn a_value_with_a_ttl_expires_on_the_server() {
    let t = TestKv::open().await;
    let v = value(1, "pod", b"brief");
    t.kv.put_if_newer("/ttl/x", &v, Some(Duration::from_secs(1)))
        .await
        .unwrap();
    t.kv.put_if_newer("/ttl/y", &value(2, "pod", b"kept"), None)
        .await
        .unwrap();
    assert_eq!(t.kv.get("/ttl/x").await.unwrap(), Some(v));

    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while t.kv.get("/ttl/x").await.unwrap().is_some() && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert_eq!(t.kv.get("/ttl/x").await.unwrap(), None);
    let left: Vec<u64> =
        t.kv.scan("ttl.>")
            .await
            .values
            .iter()
            .map(|v| v.revision)
            .collect();
    assert_eq!(left, vec![2]);

    // A new write over the marker the TTL left behind succeeds.
    let again = value(3, "pod", b"again");
    assert_eq!(
        t.kv.put_if_newer("/ttl/x", &again, None).await.unwrap(),
        PutOutcome::Stored
    );
    assert_eq!(t.kv.get("/ttl/x").await.unwrap(), Some(again));
    t.remove().await;
}

/// A bucket that cannot be read takes nothing away from the ones that can:
/// the scan returns their values and one error for it.
#[tokio::test]
#[ignore = "needs a NATS server with JetStream"]
async fn a_scan_keeps_what_the_readable_buckets_hold() {
    let t = TestKv::open().await;
    // Two namespaces in different buckets.
    let first = "/ns0/x";
    let bucket_of_first = bucket_of(&kv_key(first).unwrap()).unwrap();
    let second = (1..64)
        .map(|n| format!("/ns{n}/x"))
        .find(|a| bucket_of(&kv_key(a).unwrap()).unwrap() != bucket_of_first)
        .expect("a namespace in another bucket");
    t.kv.put_if_newer(first, &value(1, "pod", b"lost"), None)
        .await
        .unwrap();
    t.kv.put_if_newer(&second, &value(2, "pod", b"kept"), None)
        .await
        .unwrap();

    let context = jetstream::new(t.client.clone());
    context
        .delete_key_value(t.kv.bucket_names().nth(bucket_of_first).unwrap())
        .await
        .expect("delete one bucket");
    let scan = t.kv.scan(">").await;
    assert_eq!(scan.errors.len(), 1, "the missing bucket is one error");
    assert!(!scan.is_complete());
    let revisions: Vec<u64> = scan.values.iter().map(|v| v.revision).collect();
    assert_eq!(revisions, vec![2], "the other buckets still answer");
    t.remove().await;
}

/// A pod opening the buckets leaves what an operator set on one, and so
/// another pod's flags, alone.
#[tokio::test]
#[ignore = "needs a NATS server with JetStream"]
async fn opening_again_keeps_a_buckets_settings() {
    let t = TestKv::open().await;
    let context = jetstream::new(t.client.clone());
    let mut config = t.stream(0).await.cached_info().config.clone();
    config.max_bytes = 1 << 20;
    context
        .update_stream(&config)
        .await
        .expect("operator update");

    let _again = t.reopen().await;
    let held = t.stream(0).await.cached_info().config.clone();
    assert_eq!(held.max_bytes, 1 << 20, "the operator's limit stays");
    assert!(held.allow_message_ttl);
    t.remove().await;
}

/// A bucket someone made without per-key TTLs gets them, since the writes
/// use them, and keeps its other settings.
#[tokio::test]
#[ignore = "needs a NATS server with JetStream"]
async fn a_bucket_without_ttls_gets_them() {
    let t = TestKv::open().await;
    let name = t.kv.bucket_names().next().unwrap().to_string();
    let context = jetstream::new(t.client.clone());
    context.delete_key_value(&name).await.expect("delete");
    context
        .create_key_value(kv::Config {
            bucket: name.clone(),
            history: 1,
            max_bytes: 1 << 20,
            storage: StorageType::Memory,
            ..Default::default()
        })
        .await
        .expect("a bucket without TTLs");
    assert!(!t.stream(0).await.cached_info().config.allow_message_ttl);

    let again = t.reopen().await;
    let held = t.stream(0).await.cached_info().config.clone();
    assert!(held.allow_message_ttl, "per-key TTLs on");
    assert_eq!(held.max_bytes, 1 << 20, "its limit stays");
    let address = (0..64)
        .map(|n| format!("/ns{n}/x"))
        .find(|a| bucket_of(&kv_key(a).unwrap()) == Some(0))
        .unwrap();
    again
        .put_if_newer(
            &address,
            &value(1, "pod", b"brief"),
            Some(Duration::from_secs(1)),
        )
        .await
        .expect("a write with a TTL");
    t.remove().await;
}

/// The compare-and-set a strict write is made of: an entry's sequence, and
/// a write that lands only while the entry is still at it.
#[tokio::test]
#[ignore = "needs a NATS server with JetStream"]
async fn a_put_at_lands_only_on_the_sequence_it_read() {
    let t = TestKv::open().await;
    let none = t.kv.entry("/room/cas").await.unwrap();
    assert_eq!(none.value, None);
    assert_eq!(none.sequence, 0);

    let first = value(1, "pod-a", b"one");
    assert!(t.kv.put_at("/room/cas", &first, 0, None).await.unwrap());
    let read = t.kv.entry("/room/cas").await.unwrap();
    assert_eq!(read.value, Some(first.clone()));
    assert!(read.sequence > 0);

    // A second writer that read before the first wrote loses.
    let late = value(2, "pod-b", b"two");
    assert!(!t.kv.put_at("/room/cas", &late, 0, None).await.unwrap());

    let locked = KvValue {
        lock: Some(KvLock {
            holder: "s.pod-a".into(),
            until_ms: 42,
        }),
        ..value(2, "pod-a", b"two")
    };
    assert!(t
        .kv
        .put_at("/room/cas", &locked, read.sequence, None)
        .await
        .unwrap());
    assert!(!t
        .kv
        .put_at("/room/cas", &late, read.sequence, None)
        .await
        .unwrap());
    let now = t.kv.entry("/room/cas").await.unwrap();
    assert_eq!(now.value, Some(locked.clone()));
    assert!(now.sequence > read.sequence);
    assert_eq!(t.kv.get("/room/cas").await.unwrap(), Some(locked));
    t.remove().await;
}
