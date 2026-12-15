//! The store's indexes against a full scan, over random operations.

use super::namespace;
use crate::address::glob_match;
use crate::state::{EvictionStrategy, StateStore, StateStoreConfig};
use crate::Value;
use std::collections::HashMap;

struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
}

const NAMESPACES: [&str; 4] = ["/a", "/b", "/c/d", "e"];
const PATTERNS: [&str; 9] = [
    "/a/**",
    "/a/*",
    "/c/d/1*",
    "/c/**",
    "e/**",
    "**",
    "/b/3",
    "/*/x",
    "/c/d/{1,2}",
];

fn keys(store: &StateStore) -> HashMap<String, u64> {
    store
        .params
        .iter()
        .map(|(address, param)| (address.to_string(), store.eviction_key(param)))
        .collect()
}

fn run(eviction: EvictionStrategy, seed: u64) {
    let mut store = StateStore::with_config(StateStoreConfig {
        max_params: Some(40),
        max_bytes: None,
        param_ttl: None,
        eviction,
    });
    let mut rng = Rng(seed);
    for step in 0..20_000 {
        let ns = NAMESPACES[rng.below(NAMESPACES.len())];
        let address = format!("{ns}/{}", rng.below(60));
        let before = keys(&store);
        match rng.below(10) {
            0..=5 => {
                store
                    .set(&address, Value::Int(step), "w", None, false, false, None)
                    .unwrap();
            }
            6 | 7 => {
                store.get_value_mut(&address);
            }
            8 => {
                store.remove(&address);
            }
            _ if rng.below(200) == 0 => store.clear(),
            _ => {
                let pattern = PATTERNS[rng.below(PATTERNS.len())];
                let mut got: Vec<&str> = store
                    .get_matching(pattern)
                    .iter()
                    .map(|(a, _)| *a)
                    .collect();
                let mut want: Vec<&str> = store
                    .params
                    .keys()
                    .map(|a| &**a)
                    .filter(|a| glob_match(pattern, a))
                    .collect();
                got.sort_unstable();
                want.sort_unstable();
                assert_eq!(got, want, "step {step}: {pattern}");
            }
        }

        // Whatever a write evicted had the least keys of its namespace.
        let after = keys(&store);
        let evicted: Vec<(&String, &u64)> = before
            .iter()
            .filter(|(a, _)| !after.contains_key(*a) && **a != address)
            .collect();
        for (gone, key) in &evicted {
            let ns = namespace(gone);
            let least_left = before
                .iter()
                .filter(|(a, _)| namespace(a) == ns && after.contains_key(*a) && **a != address)
                .map(|(_, k)| *k)
                .min();
            assert!(
                least_left.is_none_or(|least| **key <= least),
                "step {step}: evicted {gone} at {key}, {ns} kept one at {least_left:?}"
            );
        }
        assert!(store.len() <= 40);
        for ns in NAMESPACES {
            let live = after.keys().filter(|a| namespace(a) == ns).count();
            assert!(store.usage.index.queued(ns) <= 2 * live + 65, "step {step}");
        }
    }
}

#[test]
fn lru_evicts_the_least_recently_used() {
    for seed in [1, 2, 3] {
        run(EvictionStrategy::Lru, seed * 7919);
    }
}

#[test]
fn oldest_first_evicts_the_oldest() {
    for seed in [1, 2, 3] {
        run(EvictionStrategy::OldestFirst, seed * 104_729);
    }
}

#[test]
fn writing_and_removing_without_evicting_keeps_the_queue_bounded() {
    let mut store = StateStore::with_config(StateStoreConfig {
        max_params: Some(1000),
        max_bytes: None,
        param_ttl: None,
        eviction: EvictionStrategy::Lru,
    });
    store
        .set("/a/stays", Value::Int(0), "w", None, false, false, None)
        .unwrap();
    for i in 0..10_000 {
        store
            .set("/a/churn", Value::Int(i), "w", None, false, false, None)
            .unwrap();
        store.remove("/a/churn");
    }
    assert!(store.usage.index.queued("/a") <= 2 + 65);
}
