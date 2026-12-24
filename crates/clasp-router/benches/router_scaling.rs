//! Single-node scaling benchmarks for the router hot paths.
//!
//! These measure throughput as a function of concurrency so the effect of the
//! sharded parameter store and the read-lock match path is visible:
//!
//! - `concurrent_set` exercises the parameter store. With the sharded store,
//!   throughput should rise with thread count instead of flat-lining on a
//!   single global write lock.
//! - `concurrent_find` exercises subscription matching, a read-lock path.
//!   Concurrent matches do not serialize against each other, which is the
//!   evidence that the subscription trie does not need sharding for the
//!   publish/match hot path (only subscribe/unsubscribe churn contends).
//! - `subscribe_unsubscribe_churn` exercises the one path that takes the trie's
//!   single write lock, measuring the write-lock ceiling and its scaling. This
//!   is the evidence for deciding whether the trie needs sharding (#14).
//! - `find_under_churn` measures match throughput while a background thread
//!   churns subscriptions, showing how much sustained write activity stalls the
//!   read/match hot path through lock contention and trie-mutation cache traffic.
//!
//! Run with: cargo bench -p clasp-router

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use clasp_core::{SubscribeOptions, Value};
use clasp_router::subscription::Subscription;
use clasp_router::{RouterState, SubscriptionManager};
use criterion::{criterion_group, criterion_main, BenchmarkId, Criterion, Throughput};

const OPS_PER_THREAD: u64 = 5_000;
const THREAD_COUNTS: [usize; 4] = [1, 2, 4, 8];

fn concurrent_set(c: &mut Criterion) {
    let mut group = c.benchmark_group("concurrent_set");
    group.sample_size(10);
    group.warm_up_time(Duration::from_secs(1));
    group.measurement_time(Duration::from_secs(3));

    for &threads in &THREAD_COUNTS {
        // Pre-build addresses so string formatting stays out of the timed loop.
        let addrs: Arc<Vec<Vec<String>>> = Arc::new(
            (0..threads)
                .map(|t| (0..OPS_PER_THREAD).map(|i| format!("/t{t}/p{i}")).collect())
                .collect(),
        );

        group.throughput(Throughput::Elements(OPS_PER_THREAD * threads as u64));
        group.bench_with_input(
            BenchmarkId::from_parameter(threads),
            &threads,
            |b, &threads| {
                b.iter_custom(|iters| {
                    let mut elapsed = Duration::ZERO;
                    for _ in 0..iters {
                        let state = Arc::new(RouterState::new());
                        let start = Instant::now();
                        std::thread::scope(|s| {
                            for t in 0..threads {
                                let state = Arc::clone(&state);
                                let addrs = Arc::clone(&addrs);
                                s.spawn(move || {
                                    let session = format!("s{t}");
                                    for (i, addr) in addrs[t].iter().enumerate() {
                                        let _ = state.set(
                                            addr,
                                            Value::Int(i as i64),
                                            &session,
                                            None,
                                            false,
                                            false,
                                            None,
                                        );
                                    }
                                });
                            }
                        });
                        elapsed += start.elapsed();
                    }
                    elapsed
                });
            },
        );
    }
    group.finish();
}

fn concurrent_find(c: &mut Criterion) {
    // Build a manager with a realistic mix of literal and wildcard subscriptions.
    let mgr = Arc::new(SubscriptionManager::new());
    for i in 0..1000u32 {
        mgr.add(
            Subscription::new(
                i,
                format!("s{i}"),
                &format!("/zone{}/light/{}/level", i % 16, i),
                vec![],
                SubscribeOptions::default(),
            )
            .unwrap(),
        );
    }
    for i in 0..50u32 {
        mgr.add(
            Subscription::new(
                10_000 + i,
                format!("w{i}"),
                &format!("/zone{}/**", i % 16),
                vec![],
                SubscribeOptions::default(),
            )
            .unwrap(),
        );
    }

    let mut group = c.benchmark_group("concurrent_find");
    group.sample_size(10);
    group.warm_up_time(Duration::from_secs(1));
    group.measurement_time(Duration::from_secs(3));

    for &threads in &THREAD_COUNTS {
        // Pre-build query addresses so matching is the only timed work.
        let queries: Arc<Vec<Vec<String>>> = Arc::new(
            (0..threads)
                .map(|t| {
                    (0..OPS_PER_THREAD)
                        .map(|i| format!("/zone{}/light/{}/level", (t as u64 + i) % 16, i % 1000))
                        .collect()
                })
                .collect(),
        );

        group.throughput(Throughput::Elements(OPS_PER_THREAD * threads as u64));
        group.bench_with_input(
            BenchmarkId::from_parameter(threads),
            &threads,
            |b, &threads| {
                b.iter_custom(|iters| {
                    let mut elapsed = Duration::ZERO;
                    for _ in 0..iters {
                        let start = Instant::now();
                        std::thread::scope(|s| {
                            for t in 0..threads {
                                let mgr = Arc::clone(&mgr);
                                let queries = Arc::clone(&queries);
                                s.spawn(move || {
                                    for addr in &queries[t] {
                                        let _ = mgr.find_subscribers(addr, None);
                                    }
                                });
                            }
                        });
                        elapsed += start.elapsed();
                    }
                    elapsed
                });
            },
        );
    }
    group.finish();
}

/// Subscribe/unsubscribe churn: the one path that contends on the subscription
/// trie's single `RwLock<TrieInner>` write lock. Each thread repeatedly adds a
/// subscription and immediately removes it, so every operation takes the write
/// lock. This measures the write-lock ceiling and how it scales with threads,
/// which is the evidence needed to decide whether the trie needs sharding (#14).
///
/// Interpretation: if the ceiling stays far above any realistic churn rate (real
/// clients subscribe/unsubscribe a handful of times per session, not thousands
/// of times per second), the single write lock is not a practical bottleneck and
/// sharding is not worth its correctness risk. If throughput collapses with more
/// threads, sharding is justified.
fn subscribe_unsubscribe_churn(c: &mut Criterion) {
    let mut group = c.benchmark_group("subscribe_unsubscribe_churn");
    group.sample_size(10);
    group.warm_up_time(Duration::from_secs(1));
    group.measurement_time(Duration::from_secs(3));

    for &threads in &THREAD_COUNTS {
        // Distinct address per thread so there is no logical conflict; all
        // threads still serialize on the one trie write lock.
        let addrs: Arc<Vec<String>> = Arc::new(
            (0..threads)
                .map(|t| format!("/zone{}/light/{}/level", t % 16, t))
                .collect(),
        );

        // Each churn cycle is one add plus one remove: two write-lock operations.
        group.throughput(Throughput::Elements(2 * OPS_PER_THREAD * threads as u64));
        group.bench_with_input(
            BenchmarkId::from_parameter(threads),
            &threads,
            |b, &threads| {
                b.iter_custom(|iters| {
                    let mut elapsed = Duration::ZERO;
                    for _ in 0..iters {
                        // Fresh manager so removed subscriptions do not accumulate.
                        let mgr = Arc::new(SubscriptionManager::new());
                        let start = Instant::now();
                        std::thread::scope(|s| {
                            for t in 0..threads {
                                let mgr = Arc::clone(&mgr);
                                let addrs = Arc::clone(&addrs);
                                s.spawn(move || {
                                    let session = format!("s{t}");
                                    let addr = &addrs[t];
                                    for i in 0..OPS_PER_THREAD {
                                        let id = i as u32;
                                        mgr.add(
                                            Subscription::new(
                                                id,
                                                session.clone(),
                                                addr,
                                                vec![],
                                                SubscribeOptions::default(),
                                            )
                                            .unwrap(),
                                        );
                                        mgr.remove(&session, id);
                                    }
                                });
                            }
                        });
                        elapsed += start.elapsed();
                    }
                    elapsed
                });
            },
        );
    }
    group.finish();
}

/// Match throughput while one background thread churns subscriptions. The match
/// path takes a read lock and churn takes the write lock, so this measures how
/// much subscribe/unsubscribe activity stalls the publish/match hot path. Compare
/// the numbers against `concurrent_find` (same reader setup, no churn): if they
/// are close, churn does not meaningfully block matching and sharding is not
/// needed; a large drop would justify sharding (#14).
fn find_under_churn(c: &mut Criterion) {
    // Same realistic literal + wildcard subscription set as `concurrent_find`.
    let mgr = Arc::new(SubscriptionManager::new());
    for i in 0..1000u32 {
        mgr.add(
            Subscription::new(
                i,
                format!("s{i}"),
                &format!("/zone{}/light/{}/level", i % 16, i),
                vec![],
                SubscribeOptions::default(),
            )
            .unwrap(),
        );
    }
    for i in 0..50u32 {
        mgr.add(
            Subscription::new(
                10_000 + i,
                format!("w{i}"),
                &format!("/zone{}/**", i % 16),
                vec![],
                SubscribeOptions::default(),
            )
            .unwrap(),
        );
    }

    let mut group = c.benchmark_group("find_under_churn");
    group.sample_size(10);
    group.warm_up_time(Duration::from_secs(1));
    group.measurement_time(Duration::from_secs(3));

    // Cap readers so the background churn thread plus readers stay within core
    // count; otherwise CPU oversubscription, not lock contention, dominates.
    for &readers in &[1usize, 2, 4] {
        let queries: Arc<Vec<Vec<String>>> = Arc::new(
            (0..readers)
                .map(|t| {
                    (0..OPS_PER_THREAD)
                        .map(|i| format!("/zone{}/light/{}/level", (t as u64 + i) % 16, i % 1000))
                        .collect()
                })
                .collect(),
        );

        // Throughput counts reader matches; the churn thread is interference.
        group.throughput(Throughput::Elements(OPS_PER_THREAD * readers as u64));
        group.bench_with_input(
            BenchmarkId::from_parameter(readers),
            &readers,
            |b, &readers| {
                b.iter_custom(|iters| {
                    let mut elapsed = Duration::ZERO;
                    for _ in 0..iters {
                        let stop = Arc::new(AtomicBool::new(false));
                        let start = Instant::now();
                        std::thread::scope(|s| {
                            // Background writer: churn subscriptions until readers finish.
                            let mgr_w = Arc::clone(&mgr);
                            let stop_w = Arc::clone(&stop);
                            s.spawn(move || {
                                let session = "churn".to_string();
                                let mut id = 100_000u32;
                                while !stop_w.load(Ordering::Relaxed) {
                                    mgr_w.add(
                                        Subscription::new(
                                            id,
                                            session.clone(),
                                            "/zone0/churn/x",
                                            vec![],
                                            SubscribeOptions::default(),
                                        )
                                        .unwrap(),
                                    );
                                    mgr_w.remove(&session, id);
                                    id = id.wrapping_add(1);
                                }
                            });

                            // Timed readers: join them explicitly, then stop the
                            // writer so the scope can join it.
                            let mut handles = Vec::with_capacity(readers);
                            for t in 0..readers {
                                let mgr_r = Arc::clone(&mgr);
                                let queries = Arc::clone(&queries);
                                handles.push(s.spawn(move || {
                                    for addr in &queries[t] {
                                        let _ = mgr_r.find_subscribers(addr, None);
                                    }
                                }));
                            }
                            for h in handles {
                                let _ = h.join();
                            }
                            stop.store(true, Ordering::Relaxed);
                        });
                        elapsed += start.elapsed();
                    }
                    elapsed
                });
            },
        );
    }
    group.finish();
}

/// Repeated SETs to a small set of existing parameters with a stable writer,
/// modeling real-time parameter streaming (a slider updating one address at high
/// rate). Unlike `concurrent_set` (distinct addresses, new-param inserts), every
/// SET here hits the update path, where the writer string was reallocated on each
/// update. Measures that hot-path update throughput.
fn set_hot_repeated_address(c: &mut Criterion) {
    const HOT_ADDRS: usize = 64;
    // A realistic writer identity (session-id length), so its per-update
    // reallocation cost is representative rather than a one-byte string.
    const WRITER: &str = "session-00000000-0000-0000-0000-000000000000";

    let addrs: Vec<String> = (0..HOT_ADDRS).map(|i| format!("/hot/p{i}")).collect();
    // Build the writer identity once; passing it by reference keeps writer-string
    // formatting out of the timed loop.
    let writer = WRITER.to_string();

    let mut group = c.benchmark_group("set_hot_repeated_address");
    group.sample_size(10);
    group.warm_up_time(Duration::from_secs(1));
    group.measurement_time(Duration::from_secs(3));
    group.throughput(Throughput::Elements(OPS_PER_THREAD));

    group.bench_function("single_writer", |b| {
        let state = RouterState::new();
        // Pre-populate so every timed SET takes the update path, not insert.
        for addr in &addrs {
            let _ = state.set(addr, Value::Int(0), &writer, None, false, false, None);
        }
        b.iter(|| {
            for i in 0..OPS_PER_THREAD {
                let addr = &addrs[i as usize % HOT_ADDRS];
                let _ = state.set(
                    addr,
                    Value::Int(i as i64),
                    &writer,
                    None,
                    false,
                    false,
                    None,
                );
            }
        });
    });
    group.finish();
}

/// The same repeated-update hot path as `set_hot_repeated_address`, but with
/// heap-allocating `String` values instead of `Int`. `RouterState::set` retained
/// the incoming value (a clone) to hand to change listeners after the store took
/// its own copy. With no listeners registered (the common case) that clone is
/// wasted, and for a heap value it is a per-update allocation. This isolates that
/// cost: the gap between this and the `Int` variant is the value clone, and
/// eliding the clone when no listeners are present should close it.
fn set_hot_repeated_address_string(c: &mut Criterion) {
    const HOT_ADDRS: usize = 64;
    const WRITER: &str = "session-00000000-0000-0000-0000-000000000000";
    // A representative string param value (status text, short id), long enough
    // that its allocation is the dominant per-clone cost.
    const VALUE: &str = "state:active/connected/region-us-east-1";

    let addrs: Vec<String> = (0..HOT_ADDRS).map(|i| format!("/hot/p{i}")).collect();
    let writer = WRITER.to_string();

    let mut group = c.benchmark_group("set_hot_repeated_address_string");
    group.sample_size(10);
    group.warm_up_time(Duration::from_secs(1));
    group.measurement_time(Duration::from_secs(3));
    group.throughput(Throughput::Elements(OPS_PER_THREAD));

    group.bench_function("single_writer", |b| {
        let state = RouterState::new();
        // Pre-populate so every timed SET takes the update path, not insert.
        for addr in &addrs {
            let _ = state.set(
                addr,
                Value::String(VALUE.to_string()),
                &writer,
                None,
                false,
                false,
                None,
            );
        }
        b.iter(|| {
            for i in 0..OPS_PER_THREAD {
                let addr = &addrs[i as usize % HOT_ADDRS];
                let _ = state.set(
                    addr,
                    Value::String(VALUE.to_string()),
                    &writer,
                    None,
                    false,
                    false,
                    None,
                );
            }
        });
    });
    group.finish();
}

/// A/B comparison at full core count: the sharded store versus the old single
/// global `RwLock<StateStore>` design. This isolates the value of sharding from
/// other per-op costs (allocation) that bound both designs equally. The sharded
/// store should win because concurrent SETs to different addresses do not
/// serialize on one writer lock.
fn set_lock_comparison(c: &mut Criterion) {
    use clasp_core::state::{StateStore, StateStoreConfig};
    use parking_lot::RwLock;

    const THREADS: usize = 8;
    let addrs: Arc<Vec<Vec<String>>> = Arc::new(
        (0..THREADS)
            .map(|t| (0..OPS_PER_THREAD).map(|i| format!("/t{t}/p{i}")).collect())
            .collect(),
    );

    let mut group = c.benchmark_group("set_8thread_lock_comparison");
    group.sample_size(10);
    group.warm_up_time(Duration::from_secs(1));
    group.measurement_time(Duration::from_secs(3));
    group.throughput(Throughput::Elements(OPS_PER_THREAD * THREADS as u64));

    // Sharded parameter store (current production design).
    group.bench_function("sharded", |b| {
        b.iter_custom(|iters| {
            let mut elapsed = Duration::ZERO;
            for _ in 0..iters {
                let state = Arc::new(RouterState::new());
                let start = Instant::now();
                std::thread::scope(|s| {
                    for t in 0..THREADS {
                        let state = Arc::clone(&state);
                        let addrs = Arc::clone(&addrs);
                        s.spawn(move || {
                            let session = format!("s{t}");
                            for (i, addr) in addrs[t].iter().enumerate() {
                                let _ = state.set(
                                    addr,
                                    Value::Int(i as i64),
                                    &session,
                                    None,
                                    false,
                                    false,
                                    None,
                                );
                            }
                        });
                    }
                });
                elapsed += start.elapsed();
            }
            elapsed
        });
    });

    // Single global RwLock<StateStore> (the pre-sharding design).
    group.bench_function("single_lock", |b| {
        b.iter_custom(|iters| {
            let mut elapsed = Duration::ZERO;
            for _ in 0..iters {
                let store = Arc::new(RwLock::new(StateStore::with_config(
                    StateStoreConfig::unlimited(),
                )));
                let start = Instant::now();
                std::thread::scope(|s| {
                    for t in 0..THREADS {
                        let store = Arc::clone(&store);
                        let addrs = Arc::clone(&addrs);
                        s.spawn(move || {
                            let session = format!("s{t}");
                            for (i, addr) in addrs[t].iter().enumerate() {
                                let _ = store.write().set(
                                    addr,
                                    Value::Int(i as i64),
                                    &session,
                                    None,
                                    false,
                                    false,
                                    None,
                                );
                            }
                        });
                    }
                });
                elapsed += start.elapsed();
            }
            elapsed
        });
    });

    group.finish();
}

criterion_group!(
    benches,
    concurrent_set,
    set_hot_repeated_address,
    set_hot_repeated_address_string,
    concurrent_find,
    subscribe_unsubscribe_churn,
    find_under_churn,
    set_lock_comparison
);
criterion_main!(benches);
