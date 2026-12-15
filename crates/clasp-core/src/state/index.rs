//! Indexes over a store's addresses, kept by [`Usage`](super::usage::Usage):
//! the addresses in order, so a pattern with a literal prefix reads only the
//! addresses under that prefix, and, in a store that evicts, each
//! namespace's params in eviction order.

use std::cmp::Reverse;
use std::collections::{BTreeSet, BinaryHeap, HashMap};
use std::ops::Bound;
use std::sync::Arc;

#[derive(Debug, Default, Clone)]
pub(super) struct Index {
    addresses: BTreeSet<Arc<str>>,
    /// Per namespace, in a store that evicts.
    order: Option<HashMap<String, Queue>>,
}

/// A namespace's params, least eviction key first.
///
/// Lazy: a param's key grows each time it is written or read, and its entry
/// is brought up to date only when it reaches the front (see
/// `StateStore::next_victim`). An address can also have an entry left over
/// from before it was removed and written again; such entries are dropped
/// as they surface, and the queue is rebuilt if they pile up.
type Queue = BinaryHeap<Reverse<(u64, Arc<str>)>>;

impl Index {
    /// `evicts`: whether to keep the eviction order.
    pub(super) fn new(evicts: bool) -> Self {
        Self {
            addresses: BTreeSet::new(),
            order: evicts.then(HashMap::new),
        }
    }

    pub(super) fn insert(&mut self, namespace: &str, address: &Arc<str>, key: u64) {
        self.addresses.insert(Arc::clone(address));
        self.push(namespace, key, Arc::clone(address));
    }

    pub(super) fn remove(&mut self, address: &str) {
        self.addresses.remove(address);
    }

    /// A namespace has no params left: drop its queue.
    pub(super) fn forget(&mut self, namespace: &str) {
        if let Some(order) = &mut self.order {
            order.remove(namespace);
        }
    }

    pub(super) fn clear(&mut self) {
        self.addresses.clear();
        if let Some(order) = &mut self.order {
            order.clear();
        }
    }

    /// The addresses that start with `prefix`, in order.
    pub(super) fn under<'a>(&'a self, prefix: &'a str) -> impl Iterator<Item = &'a Arc<str>> + 'a {
        self.addresses
            .range::<str, _>((Bound::Included(prefix), Bound::Unbounded))
            .take_while(move |address| address.starts_with(prefix))
    }

    /// Whether the eviction order is kept.
    pub(super) fn orders(&self) -> bool {
        self.order.is_some()
    }

    pub(super) fn push(&mut self, namespace: &str, key: u64, address: Arc<str>) {
        if let Some(order) = &mut self.order {
            match order.get_mut(namespace) {
                Some(queue) => queue.push(Reverse((key, address))),
                None => {
                    let mut queue = Queue::new();
                    queue.push(Reverse((key, address)));
                    order.insert(namespace.to_string(), queue);
                }
            }
        }
    }

    /// The front entry of `namespace`'s queue.
    pub(super) fn pop(&mut self, namespace: &str) -> Option<(u64, Arc<str>)> {
        let queue = self.order.as_mut()?.get_mut(namespace)?;
        queue.pop().map(|Reverse(entry)| entry)
    }

    /// Entries in `namespace`'s queue.
    pub(super) fn queued(&self, namespace: &str) -> usize {
        self.order
            .as_ref()
            .and_then(|order| order.get(namespace))
            .map_or(0, Queue::len)
    }

    /// Take `namespace`'s queue, to rebuild it.
    pub(super) fn take(&mut self, namespace: &str) -> Queue {
        self.order
            .as_mut()
            .and_then(|order| order.get_mut(namespace))
            .map(std::mem::take)
            .unwrap_or_default()
    }
}

/// The part of `pattern` every matching address starts with: the pattern
/// up to its first segment with a glob character, or all of it if it has
/// none. A literal segment matches only itself, so an address that matches
/// has the same segments before that one.
pub(super) fn literal_prefix(pattern: &str) -> &str {
    let mut start = 0;
    for segment in pattern.split('/') {
        if segment.contains(['*', '?', '[', '{', '\\']) {
            return &pattern[..start];
        }
        start += segment.len() + 1;
    }
    pattern
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_literal_prefix_ends_before_the_first_glob_segment() {
        assert_eq!(literal_prefix("/a/b/**"), "/a/b/");
        assert_eq!(literal_prefix("/a/*/c"), "/a/");
        assert_eq!(literal_prefix("/a/zone5*/c"), "/a/");
        assert_eq!(literal_prefix("/a/b"), "/a/b");
        assert_eq!(literal_prefix("**"), "");
        assert_eq!(literal_prefix("/**"), "/");
        assert_eq!(literal_prefix("a/{x,y}"), "a/");
        assert_eq!(literal_prefix(""), "");
    }

    #[test]
    fn under_reads_only_the_prefix() {
        let mut index = Index::new(false);
        for address in ["/a/b", "/a/b/c", "/a/bc", "/a/c", "/b", "/a/"] {
            index.insert("/a", &Arc::from(address), 0);
        }
        let under: Vec<&str> = index.under("/a/b").map(|a| &**a).collect();
        assert_eq!(under, ["/a/b", "/a/b/c", "/a/bc"]);
        let under: Vec<&str> = index.under("/a/b/").map(|a| &**a).collect();
        assert_eq!(under, ["/a/b/c"]);
        assert_eq!(index.under("").count(), 6);
    }
}
