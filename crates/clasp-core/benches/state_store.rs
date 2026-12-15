//! State store benchmarks: a pattern snapshot among many params, and
//! writing new addresses into a full store.

use clasp_core::state::{EvictionStrategy, StateStore, StateStoreConfig};
use clasp_core::Value;
use criterion::{black_box, criterion_group, criterion_main, BatchSize, Criterion};

/// `namespaces` namespaces of `each` params: `/ns{i}/p{j}`.
fn filled(config: StateStoreConfig, namespaces: usize, each: usize) -> StateStore {
    let mut store = StateStore::with_config(config);
    for i in 0..namespaces {
        for j in 0..each {
            store
                .set(
                    &format!("/ns{i}/p{j}"),
                    Value::Int(1),
                    "w",
                    None,
                    false,
                    false,
                    None,
                )
                .unwrap();
        }
    }
    store
}

fn snapshot(c: &mut Criterion) {
    let store = filled(StateStoreConfig::unlimited(), 1000, 100);
    c.bench_function("state/get_matching one namespace of 100k params", |b| {
        b.iter(|| black_box(store.get_matching(black_box("/ns500/**")).len()))
    });
    c.bench_function("state/get_matching one address of 100k params", |b| {
        b.iter(|| black_box(store.get_matching(black_box("/ns500/p7")).len()))
    });
}

fn writes(c: &mut Criterion) {
    // The relay's default: 100k params over 16 shards.
    let config = |eviction| StateStoreConfig {
        max_params: Some(6250),
        max_bytes: None,
        param_ttl: None,
        eviction,
    };
    for (name, eviction) in [
        ("lru", EvictionStrategy::Lru),
        ("oldest", EvictionStrategy::OldestFirst),
    ] {
        let mut store = filled(config(eviction), 50, 125);
        let mut n = 0u64;
        c.bench_function(
            &format!("state/set new address in a full store ({name})"),
            |b| {
                b.iter_batched(
                    || {
                        n += 1;
                        format!("/ns{}/new{n}", n % 50)
                    },
                    |address| {
                        store
                            .set(&address, Value::Int(2), "w", None, false, false, None)
                            .unwrap()
                    },
                    BatchSize::SmallInput,
                )
            },
        );
    }
    let mut store = filled(config(EvictionStrategy::Lru), 50, 125);
    c.bench_function("state/set an existing address", |b| {
        b.iter(|| {
            store
                .set(
                    black_box("/ns7/p7"),
                    Value::Int(3),
                    "w",
                    None,
                    false,
                    false,
                    None,
                )
                .unwrap()
        })
    });
}

criterion_group!(benches, snapshot, writes);
criterion_main!(benches);
