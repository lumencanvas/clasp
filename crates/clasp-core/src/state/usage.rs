//! What a store's params hold, and making room within its limits.
//!
//! A store counts its params and their bytes (an estimate, see
//! [`param_bytes`]), in all and per namespace: an address's first segment,
//! `/chat` for `/chat/room/1`. When a write would take it past
//! `max_params` or `max_bytes`, it evicts from the namespace holding the
//! most bytes, least recently used (or oldest) first. A tenant writing many
//! or large values to its own namespace so evicts its own params before
//! anyone else's, as long as it holds the most.

use super::index::Index;
use super::{EvictionStrategy, ParamState, StateStore, UpdateError};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// Params and bytes, in all and per namespace, and the indexes over them.
#[derive(Debug, Default, Clone)]
pub(super) struct Usage {
    pub(super) bytes: usize,
    namespaces: HashMap<String, Held>,
    pub(super) index: Index,
}

#[derive(Debug, Default, Clone, Copy)]
struct Held {
    params: usize,
    bytes: usize,
}

/// The namespace of `address`: its first segment, with the leading slash.
pub(super) fn namespace(address: &str) -> &str {
    let after_slash = usize::from(address.starts_with('/'));
    match address[after_slash..].find('/') {
        Some(end) => &address[..after_slash + end],
        None => address,
    }
}

/// Roughly the memory `param` at `address` holds.
pub(super) fn param_bytes(address: &str, param: &ParamState) -> usize {
    96 + address.len()
        + param.writer.len()
        + param.value.approx_bytes()
        + param.lock_holder.as_ref().map_or(0, String::len)
        + param.origin.as_ref().map_or(0, String::len)
}

impl Usage {
    /// `evicts`: whether the store can evict, so needs the eviction order.
    pub(super) fn new(evicts: bool) -> Self {
        Self {
            index: Index::new(evicts),
            ..Self::default()
        }
    }

    /// A new param at `address`, holding `bytes`, with eviction key `key`.
    pub(super) fn add(&mut self, address: &Arc<str>, bytes: usize, key: u64) {
        self.bytes += bytes;
        let ns = namespace(address);
        let held = self.namespaces.entry(ns.to_string()).or_default();
        held.params += 1;
        held.bytes += bytes;
        self.index.insert(ns, address, key);
    }

    pub(super) fn remove(&mut self, address: &str, bytes: usize) {
        self.bytes = self.bytes.saturating_sub(bytes);
        let ns = namespace(address);
        if let Some(held) = self.namespaces.get_mut(ns) {
            held.params = held.params.saturating_sub(1);
            held.bytes = held.bytes.saturating_sub(bytes);
            if held.params == 0 {
                self.namespaces.remove(ns);
                self.index.forget(ns);
            }
        }
        self.index.remove(address);
    }

    pub(super) fn resize(&mut self, address: &str, before: usize, after: usize) {
        self.bytes = (self.bytes + after).saturating_sub(before);
        if let Some(held) = self.namespaces.get_mut(namespace(address)) {
            held.bytes = (held.bytes + after).saturating_sub(before);
        }
    }

    pub(super) fn clear(&mut self) {
        self.bytes = 0;
        self.namespaces.clear();
        self.index.clear();
    }

    /// The namespace holding the most bytes (the first of
    /// [`largest_first`](Self::largest_first)).
    fn largest(&self) -> Option<String> {
        self.namespaces
            .iter()
            .max_by(|a, b| a.1.bytes.cmp(&b.1.bytes).then_with(|| b.0.cmp(a.0)))
            .map(|(ns, _)| ns.clone())
    }

    /// Namespaces, the most bytes first.
    fn largest_first(&self) -> Vec<String> {
        let mut namespaces: Vec<(&String, usize)> = self
            .namespaces
            .iter()
            .map(|(ns, held)| (ns, held.bytes))
            .collect();
        namespaces.sort_unstable_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
        namespaces.into_iter().map(|(ns, _)| ns.clone()).collect()
    }
}

impl StateStore {
    /// Bytes the params hold, as [`param_bytes`] estimates them.
    pub fn bytes(&self) -> usize {
        self.usage.bytes
    }

    /// Make room for `address` to hold `size` bytes. `held` is what it holds
    /// now, `None` if it is new. Evicts other params, from the namespace
    /// holding the most bytes first; never `address` itself. Fails with
    /// [`UpdateError::AtCapacity`] when the eviction strategy is
    /// `RejectNew`, when `size` alone is past `max_bytes`, or when evicting
    /// everything else would not be enough.
    pub(super) fn make_room(
        &mut self,
        address: &str,
        held: Option<usize>,
        size: usize,
    ) -> Result<(), UpdateError> {
        if !self.over_limits(held, size) {
            return Ok(());
        }
        if self.config.eviction == EvictionStrategy::RejectNew
            || self.config.max_bytes.is_some_and(|max| size > max)
        {
            return Err(UpdateError::AtCapacity);
        }
        // Usually the largest namespace has room to give; only when it runs
        // out are the others ordered.
        let largest = self.usage.largest();
        if let Some(ns) = &largest {
            if self.evict_from(ns, address, held, size) {
                return Ok(());
            }
        }
        for ns in self.usage.largest_first() {
            if Some(&ns) != largest.as_ref() && self.evict_from(&ns, address, held, size) {
                return Ok(());
            }
        }
        Err(UpdateError::AtCapacity)
    }

    /// Evict from `ns`, never `keep`, until there is room; whether there is.
    fn evict_from(&mut self, ns: &str, keep: &str, held: Option<usize>, size: usize) -> bool {
        while let Some(victim) = self.next_victim(ns, keep) {
            self.evict(&victim);
            if !self.over_limits(held, size) {
                return true;
            }
        }
        false
    }

    fn over_limits(&self, held: Option<usize>, size: usize) -> bool {
        let params = self.params.len() + usize::from(held.is_none());
        let bytes = (self.usage.bytes + size).saturating_sub(held.unwrap_or(0));
        self.config.max_params.is_some_and(|max| params > max)
            || self.config.max_bytes.is_some_and(|max| bytes > max)
    }

    /// What orders `param` for eviction: the least goes first.
    pub(super) fn eviction_key(&self, param: &ParamState) -> u64 {
        if self.config.eviction == EvictionStrategy::Lru {
            param.last_accessed
        } else {
            param.timestamp
        }
    }

    /// Note a param just inserted at `address`.
    pub(super) fn track(&mut self, address: Arc<str>, bytes: usize, key: u64) {
        self.usage.add(&address, bytes, key);
        let ns = namespace(&address);
        let live = self.usage.namespaces.get(ns).map_or(0, |held| held.params);
        if self.usage.index.queued(ns) > 2 * live + 64 {
            self.rebuild_order(ns);
        }
    }

    /// The param in `ns` to evict next, other than `keep`.
    ///
    /// Takes entries off the front of the namespace's queue. One for a
    /// param that is gone is dropped; one whose key is behind its param's
    /// goes back with the current key. The first that is current is the
    /// least of the namespace: every param has an entry at or below its
    /// key, and that entry's key is at least this one's.
    fn next_victim(&mut self, ns: &str, keep: &str) -> Option<Arc<str>> {
        if !self.usage.index.orders() {
            return None;
        }
        let mut kept = None;
        let victim = loop {
            let Some((key, address)) = self.usage.index.pop(ns) else {
                break None;
            };
            let Some(param) = self.params.get(&*address) else {
                continue;
            };
            let current = self.eviction_key(param);
            if current != key {
                self.usage.index.push(ns, current, address);
            } else if &*address == keep {
                kept = Some((key, address));
            } else {
                break Some(address);
            }
        };
        if let Some((key, address)) = kept {
            self.usage.index.push(ns, key, address);
        }
        victim
    }

    /// Rebuild `ns`'s queue: one entry per param, at its current key.
    fn rebuild_order(&mut self, ns: &str) {
        let queue = self.usage.index.take(ns);
        let mut seen = HashSet::new();
        for std::cmp::Reverse((_, address)) in queue {
            if !seen.insert(Arc::clone(&address)) {
                continue;
            }
            if let Some(param) = self.params.get(&*address) {
                let key = self.eviction_key(param);
                self.usage.index.push(ns, key, address);
            }
        }
    }

    fn evict(&mut self, address: &str) {
        if let Some(param) = self.params.remove(address) {
            self.usage.remove(address, param_bytes(address, &param));
        }
    }
}

#[cfg(test)]
#[path = "usage_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "index_tests.rs"]
mod index_tests;
