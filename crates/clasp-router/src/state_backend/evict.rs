//! Dropping params a caller no longer needs from the in-memory store, for
//! the interest-scoped cache (see [`crate::param_store`]).

use clasp_core::state::ParamState;

use super::InMemoryStateBackend;

/// Removals made under one write lock, so a large sweep never holds a shard
/// for long.
const REMOVALS_PER_LOCK: usize = 256;

impl InMemoryStateBackend {
    /// Remove the params that are `stale` and not `wanted`. A shard is
    /// read-locked to find the stale ones, `wanted` runs with no lock held,
    /// and a param is removed only if it is still stale under the write
    /// lock: a write in between keeps it. Returns how many were removed.
    pub(crate) fn evict(
        &self,
        stale: &dyn Fn(&ParamState) -> bool,
        wanted: &dyn Fn(&str) -> bool,
    ) -> usize {
        let mut removed = 0;
        for shard in self.shards.iter() {
            let candidates = shard.read().select(stale);
            let drop: Vec<_> = candidates
                .into_iter()
                .filter(|address| !wanted(address))
                .collect();
            for chunk in drop.chunks(REMOVALS_PER_LOCK) {
                let mut store = shard.write();
                for address in chunk {
                    if store.remove_if(address, stale) {
                        removed += 1;
                    }
                }
            }
        }
        removed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state_backend::StateBackend;
    use clasp_core::state::StateStoreConfig;
    use clasp_core::Value;

    fn backend(addresses: &[&str]) -> InMemoryStateBackend {
        let b = InMemoryStateBackend::new(StateStoreConfig::unlimited());
        for address in addresses {
            b.set(address, Value::Int(1), "w", None, false, false, None)
                .unwrap();
        }
        b
    }

    #[test]
    fn drops_what_is_stale_and_not_wanted() {
        let b = backend(&["/keep/a", "/drop/a", "/drop/b"]);
        let removed = b.evict(&|_| true, &|address| address.starts_with("/keep"));
        assert_eq!(removed, 2);
        assert_eq!(b.len(), 1);
        assert!(b.get("/keep/a").is_some());
    }

    #[test]
    fn keeps_what_is_not_stale() {
        let b = backend(&["/a", "/b"]);
        b.set("/b", Value::Int(2), "w", None, false, false, None)
            .unwrap();
        let removed = b.evict(&|param| param.value == Value::Int(1), &|_| false);
        assert_eq!(removed, 1);
        assert!(b.get("/a").is_none());
        assert_eq!(b.get("/b"), Some(Value::Int(2)));
    }

    #[test]
    fn a_large_sweep_removes_everything_it_should() {
        let addresses: Vec<String> = (0..1000).map(|i| format!("/n/{i}")).collect();
        let refs: Vec<&str> = addresses.iter().map(String::as_str).collect();
        let b = backend(&refs);
        assert_eq!(b.evict(&|_| true, &|_| false), 1000);
        assert!(b.is_empty());
    }
}
