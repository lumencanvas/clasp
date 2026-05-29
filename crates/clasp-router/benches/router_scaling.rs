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
//!
//! Run with: cargo bench -p clasp-router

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
    concurrent_find,
    set_lock_comparison
);
criterion_main!(benches);
