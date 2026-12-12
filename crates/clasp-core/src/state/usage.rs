//! What a store's params hold, and making room within its limits.
//!
//! A store counts its params and their bytes (an estimate, see
//! [`param_bytes`]), in all and per namespace: an address's first segment,
//! `/chat` for `/chat/room/1`. When a write would take it past
//! `max_params` or `max_bytes`, it evicts from the namespace holding the
//! most bytes, least recently used (or oldest) first. A tenant writing many
//! or large values to its own namespace so evicts its own params before
//! anyone else's, as long as it holds the most.

use super::{EvictionStrategy, ParamState, StateStore, UpdateError};
use std::collections::HashMap;

/// Params and bytes, in all and per namespace.
#[derive(Debug, Default, Clone)]
pub(super) struct Usage {
    pub(super) bytes: usize,
    namespaces: HashMap<String, Held>,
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
    pub(super) fn add(&mut self, address: &str, bytes: usize) {
        self.bytes += bytes;
        let held = self
            .namespaces
            .entry(namespace(address).to_string())
            .or_default();
        held.params += 1;
        held.bytes += bytes;
    }

    pub(super) fn remove(&mut self, address: &str, bytes: usize) {
        self.bytes = self.bytes.saturating_sub(bytes);
        let ns = namespace(address);
        if let Some(held) = self.namespaces.get_mut(ns) {
            held.params = held.params.saturating_sub(1);
            held.bytes = held.bytes.saturating_sub(bytes);
            if held.params == 0 {
                self.namespaces.remove(ns);
            }
        }
    }

    pub(super) fn resize(&mut self, address: &str, before: usize, after: usize) {
        self.bytes = (self.bytes + after).saturating_sub(before);
        if let Some(held) = self.namespaces.get_mut(namespace(address)) {
            held.bytes = (held.bytes + after).saturating_sub(before);
        }
    }

    pub(super) fn clear(&mut self) {
        *self = Self::default();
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
        for ns in self.usage.largest_first() {
            while let Some(victim) = self.next_victim(&ns, address) {
                self.evict(&victim);
                if !self.over_limits(held, size) {
                    return Ok(());
                }
            }
        }
        Err(UpdateError::AtCapacity)
    }

    fn over_limits(&self, held: Option<usize>, size: usize) -> bool {
        let params = self.params.len() + usize::from(held.is_none());
        let bytes = (self.usage.bytes + size).saturating_sub(held.unwrap_or(0));
        self.config.max_params.is_some_and(|max| params > max)
            || self.config.max_bytes.is_some_and(|max| bytes > max)
    }

    /// The param in `ns` to evict next, other than `keep`.
    fn next_victim(&self, ns: &str, keep: &str) -> Option<String> {
        let lru = self.config.eviction == EvictionStrategy::Lru;
        self.params
            .iter()
            .filter(|(address, _)| address.as_str() != keep && namespace(address) == ns)
            .min_by_key(|(_, param)| {
                if lru {
                    param.last_accessed
                } else {
                    param.timestamp
                }
            })
            .map(|(address, _)| address.clone())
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
