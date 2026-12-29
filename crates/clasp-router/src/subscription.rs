//! Subscription management: a segment-level trie.
//!
//! Each node is a path segment; `*` (and partial wildcards such as
//! `zone5*`) and `**` are dedicated child branches. Matching runs the trie
//! as an automaton (`matching`), so its cost is the address's segments
//! times the active branches, whatever the `**` count.

use clasp_core::{address::Pattern, SignalType, SubscribeOptions};
use parking_lot::RwLock;
use std::collections::{HashMap, HashSet};

use crate::SessionId;

mod matching;
mod namespaces;
#[cfg(feature = "nats")]
pub(crate) use namespaces::NamespaceSet;

/// A subscription entry
#[derive(Debug, Clone)]
pub struct Subscription {
    /// Subscription ID (unique per session)
    pub id: u32,
    /// Session that owns this subscription
    pub session_id: SessionId,
    /// Pattern to match
    pub pattern: Pattern,
    /// Signal types to filter (empty = all)
    pub types: HashSet<SignalType>,
    /// Subscription options
    pub options: SubscribeOptions,
}

impl Subscription {
    pub fn new(
        id: u32,
        session_id: SessionId,
        pattern: &str,
        types: Vec<SignalType>,
        options: SubscribeOptions,
    ) -> Result<Self, clasp_core::Error> {
        let pattern = Pattern::compile(pattern)?;

        Ok(Self {
            id,
            session_id,
            pattern,
            types: types.into_iter().collect(),
            options,
        })
    }

    /// Check if this subscription matches an address
    pub fn matches(&self, address: &str, signal_type: Option<SignalType>) -> bool {
        // Check address pattern
        if !self.pattern.matches(address) {
            return false;
        }

        // Check signal type filter
        if !self.types.is_empty() {
            if let Some(st) = signal_type {
                if !self.types.contains(&st) {
                    return false;
                }
            }
        }

        true
    }
}

// ---------------------------------------------------------------------------
// Trie internals
// ---------------------------------------------------------------------------

/// Subscriber entry stored in trie leaf nodes
#[derive(Debug, Clone)]
struct SubscriberEntry {
    session_id: SessionId,
    sub_id: u32,
    types: HashSet<SignalType>,
    /// When set, this entry was placed in a wildcard/globstar bucket due to a
    /// partial wildcard segment (e.g. `zone5*`). The full pattern string is
    /// stored here for glob-match verification at query time.
    verify_pattern: Option<String>,
}

/// Segment-level trie node
#[derive(Debug, Default)]
struct TrieNode {
    /// Literal segment children
    children: HashMap<String, TrieNode>,
    /// Single-segment wildcard (`*`) child
    wildcard: Option<Box<TrieNode>>,
    /// Multi-segment globstar (`**`) child
    globstar: Option<Box<TrieNode>>,
    /// Subscriptions terminating at this node
    subscribers: Vec<SubscriberEntry>,
}

impl TrieNode {
    fn is_empty(&self) -> bool {
        self.subscribers.is_empty()
            && self.children.is_empty()
            && self.wildcard.is_none()
            && self.globstar.is_none()
    }

    /// Insert a subscriber entry at the path described by `segments`.
    fn insert(&mut self, segments: &[&str], entry: SubscriberEntry) {
        if segments.is_empty() {
            self.subscribers.push(entry);
            return;
        }

        let seg = segments[0];
        let rest = &segments[1..];

        if seg == "**" {
            self.globstar
                .get_or_insert_with(|| Box::new(TrieNode::default()))
                .insert(rest, entry);
        } else if seg == "*" || seg.contains('*') {
            // Pure `*` and partial wildcards (e.g. `zone5*`) both go into the
            // wildcard branch. Partial wildcards carry a verify_pattern for
            // post-match verification.
            self.wildcard
                .get_or_insert_with(|| Box::new(TrieNode::default()))
                .insert(rest, entry);
        } else {
            self.children
                .entry(seg.to_string())
                .or_default()
                .insert(rest, entry);
        }
    }

    /// Remove a specific subscriber entry by walking the segment path.
    fn remove(&mut self, segments: &[&str], session_id: &str, sub_id: u32) -> bool {
        if segments.is_empty() {
            let before = self.subscribers.len();
            self.subscribers
                .retain(|e| !(e.session_id == session_id && e.sub_id == sub_id));
            return self.subscribers.len() < before;
        }

        let seg = segments[0];
        let rest = &segments[1..];

        if seg == "**" {
            if let Some(ref mut gs) = self.globstar {
                let removed = gs.remove(rest, session_id, sub_id);
                if gs.is_empty() {
                    self.globstar = None;
                }
                return removed;
            }
            false
        } else if seg == "*" || seg.contains('*') {
            if let Some(ref mut wc) = self.wildcard {
                let removed = wc.remove(rest, session_id, sub_id);
                if wc.is_empty() {
                    self.wildcard = None;
                }
                return removed;
            }
            false
        } else {
            let key = seg.to_string();
            if let Some(child) = self.children.get_mut(&key) {
                let removed = child.remove(rest, session_id, sub_id);
                if child.is_empty() {
                    self.children.remove(&key);
                }
                removed
            } else {
                false
            }
        }
    }
}

/// Add matching subscribers to the result set, applying signal-type and
/// optional glob-match verification filters.
fn collect_filtered(
    subscribers: &[SubscriberEntry],
    signal_type: Option<SignalType>,
    address: &str,
    results: &mut HashSet<SessionId>,
) {
    for entry in subscribers {
        // Verify partial wildcard entries against the full address
        if let Some(ref pat) = entry.verify_pattern {
            if !clasp_core::address::glob_match(pat, address) {
                continue;
            }
        }

        // Signal-type filter: empty types set means "match all"
        if entry.types.is_empty() || signal_type.is_none_or(|st| entry.types.contains(&st)) {
            results.insert(entry.session_id.clone());
        }
    }
}

// ---------------------------------------------------------------------------
// Public API
// ---------------------------------------------------------------------------

/// Inner state protected by RwLock
struct TrieInner {
    root: TrieNode,
    /// Full subscription data for `remove()` return value and `len()`
    subscriptions: HashMap<(SessionId, u32), Subscription>,
    /// Subscription ids by session, so a session's removal visits only its
    /// own subscriptions.
    by_session: HashMap<SessionId, HashSet<u32>>,
    /// The namespaces the subscriptions can match.
    namespaces: namespaces::HeldNamespaces,
}

impl TrieInner {
    /// Remove one subscription from the map, the index and the trie.
    fn take(&mut self, session_id: &SessionId, id: u32) -> Option<Subscription> {
        let sub = self.subscriptions.remove(&(session_id.clone(), id))?;
        if let Some(ids) = self.by_session.get_mut(session_id) {
            ids.remove(&id);
            if ids.is_empty() {
                self.by_session.remove(session_id);
            }
        }
        let segments: Vec<&str> = sub
            .pattern
            .address()
            .segments()
            .iter()
            .map(String::as_str)
            .collect();
        self.root.remove(&segments, session_id, id);
        self.namespaces.release(&sub.pattern);
        Some(sub)
    }
}

/// Manages all subscriptions using a segment-level trie.
pub struct SubscriptionManager {
    inner: RwLock<TrieInner>,
    /// Notified when a subscription needs a namespace no other one did.
    namespace_taken: tokio::sync::Notify,
}

impl SubscriptionManager {
    pub fn new() -> Self {
        Self {
            inner: RwLock::new(TrieInner {
                root: TrieNode::default(),
                subscriptions: HashMap::new(),
                by_session: HashMap::new(),
                namespaces: Default::default(),
            }),
            namespace_taken: tokio::sync::Notify::new(),
        }
    }

    /// Add a subscription.
    ///
    /// If `(session_id, id)` already had a subscription, its stale trie entry is
    /// removed first (so the old pattern stops matching) and the displaced
    /// subscription is returned, so the caller can release any per-pattern state
    /// it tracked for it.
    pub fn add(&self, sub: Subscription) -> Option<Subscription> {
        let pattern_segments: Vec<String> = sub.pattern.address().segments().to_vec();
        let segments: Vec<&str> = pattern_segments.iter().map(|s| s.as_str()).collect();

        // Determine if any segment is a partial wildcard (contains `*` but
        // isn't exactly `*` or `**`)
        let has_partial_wildcard = pattern_segments
            .iter()
            .any(|s| s.contains('*') && s != "*" && s != "**");

        let entry = SubscriberEntry {
            session_id: sub.session_id.clone(),
            sub_id: sub.id,
            types: sub.types.clone(),
            verify_pattern: if has_partial_wildcard {
                Some(sub.pattern.address().as_str().to_string())
            } else {
                None
            },
        };

        let mut inner = self.inner.write();
        // Evict any prior subscription under the same (session, id): remove its
        // trie entry so the old pattern no longer matches, and hand it back.
        let displaced = inner.take(&sub.session_id, sub.id);
        inner.root.insert(&segments, entry);
        inner
            .by_session
            .entry(sub.session_id.clone())
            .or_default()
            .insert(sub.id);
        if inner.namespaces.hold(&sub.pattern) {
            self.namespace_taken.notify_one();
        }
        inner
            .subscriptions
            .insert((sub.session_id.clone(), sub.id), sub);
        displaced
    }

    /// The namespaces some subscription here can match, read under the
    /// same lock that adds a subscription.
    #[cfg(feature = "nats")]
    pub(crate) fn namespaces(&self) -> NamespaceSet {
        self.inner.read().namespaces.set()
    }

    /// Notified when a subscription needs a namespace no other one did.
    #[cfg(feature = "nats")]
    pub(crate) fn namespace_taken(&self) -> &tokio::sync::Notify {
        &self.namespace_taken
    }

    /// Remove a subscription
    pub fn remove(&self, session_id: &SessionId, id: u32) -> Option<Subscription> {
        self.inner.write().take(session_id, id)
    }

    /// Remove all subscriptions for a session, returning their patterns.
    ///
    /// The returned patterns must not be used to release cross-pod bus
    /// interest: not every subscription registered any (adapter sessions do
    /// not). Interest is released per session by `BusInterest::remove_session`.
    pub fn remove_session(&self, session_id: &SessionId) -> Vec<String> {
        let mut inner = self.inner.write();
        let ids = inner.by_session.remove(session_id).unwrap_or_default();
        ids.into_iter()
            .filter_map(|id| inner.take(session_id, id))
            .map(|sub| sub.pattern.address().as_str().to_string())
            .collect()
    }

    /// A session's subscriptions.
    pub(crate) fn of_session(&self, session_id: &SessionId) -> Vec<Subscription> {
        let inner = self.inner.read();
        inner
            .by_session
            .get(session_id)
            .into_iter()
            .flatten()
            .filter_map(|id| inner.subscriptions.get(&(session_id.clone(), *id)).cloned())
            .collect()
    }

    /// The pattern of every subscription, built-in sessions' included.
    pub(crate) fn patterns(&self, skip: impl Fn(&SessionId) -> bool) -> Vec<String> {
        self.inner
            .read()
            .subscriptions
            .values()
            .filter(|s| !skip(&s.session_id))
            .map(|s| s.pattern.address().as_str().to_string())
            .collect()
    }

    /// Find all sessions subscribed to an address
    pub fn find_subscribers(
        &self,
        address: &str,
        signal_type: Option<SignalType>,
    ) -> Vec<SessionId> {
        // Split the address into segments. The address is untrusted input (a
        // client PUBLISH/SET or a cross-pod bus signal) and is not validated
        // by `Address::parse` before it gets here, so this must not index by
        // byte offset: a leading multibyte character would make offset 1 a
        // non-char boundary and panic.
        //
        // A leading '/' is stripped. An address without one is segmented as if
        // it had one, so "foo/bar" is looked up like "/foo/bar". Such
        // addresses are still accepted by SET/PUBLISH today, and this keeps
        // them reaching catch-all subscribers as they always have while no
        // longer discarding their first character. "" and "/" both yield the
        // single empty segment that the root pattern "/" is stored under.
        let segments: Vec<&str> = address
            .strip_prefix('/')
            .unwrap_or(address)
            .split('/')
            .collect();

        let mut results = HashSet::new();
        let inner = self.inner.read();
        matching::find_matches(&inner.root, &segments, signal_type, address, &mut results);

        results.into_iter().collect()
    }

    /// Get subscription count
    pub fn len(&self) -> usize {
        self.inner.read().subscriptions.len()
    }

    /// Check if empty
    pub fn is_empty(&self) -> bool {
        self.inner.read().subscriptions.is_empty()
    }
}

impl Default for SubscriptionManager {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod cost_tests;
#[cfg(test)]
mod reference_tests;
#[cfg(test)]
mod tests;
