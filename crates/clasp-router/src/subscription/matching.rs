//! Matching an address against the subscription trie without backtracking.
//!
//! The trie is run as an automaton: a set of active states advances one
//! address segment at a time, deduplicated at every step, so the cost is
//! the number of segments times the number of active states, never the
//! number of ways the `**` wildcards could split the address.
//!
//! Semantics (as `glob_match`): `*` is one segment; `**` is zero or more
//! segments in the middle of a pattern and one or more at its end.

use super::{collect_filtered, SubscriberEntry, TrieNode};
use crate::SessionId;
use clasp_core::SignalType;
use std::collections::HashSet;

#[derive(Clone, Copy)]
enum State<'a> {
    /// At a node: the pattern so far matched the segments so far.
    At(&'a TrieNode),
    /// Inside the `**` whose branch is this node, either before it took a
    /// segment or after it took at least one.
    Globstar(&'a TrieNode, bool),
}

impl<'a> State<'a> {
    fn key(self) -> (usize, u8) {
        match self {
            State::At(n) => (n as *const TrieNode as usize, 0),
            State::Globstar(n, false) => (n as *const TrieNode as usize, 1),
            State::Globstar(n, true) => (n as *const TrieNode as usize, 2),
        }
    }

    /// The node whose edges this state follows.
    fn node(self) -> &'a TrieNode {
        match self {
            State::At(n) | State::Globstar(n, _) => n,
        }
    }

    /// Subscribers whose pattern ends in this state.
    fn ending(self) -> &'a [SubscriberEntry] {
        match self {
            State::At(n) | State::Globstar(n, true) => &n.subscribers,
            // A trailing `**` must take a segment.
            State::Globstar(_, false) => &[],
        }
    }
}

/// Up to this many active states are deduplicated by a linear scan, which
/// is cheaper than hashing for the few states a lookup usually has. Past
/// it, a hash set keeps a wide trie from making each step quadratic.
const LINEAR_STATES: usize = 16;

/// A deduplicated set of active states.
#[derive(Default)]
struct States<'a> {
    list: Vec<State<'a>>,
    /// Keys of `list`, once it outgrows [`LINEAR_STATES`].
    seen: Option<HashSet<(usize, u8)>>,
}

impl<'a> States<'a> {
    /// Whether `key` is new; records it.
    fn insert(&mut self, key: (usize, u8)) -> bool {
        if let Some(seen) = &mut self.seen {
            return seen.insert(key);
        }
        if self.list.iter().any(|s| s.key() == key) {
            return false;
        }
        if self.list.len() >= LINEAR_STATES {
            let mut seen: HashSet<(usize, u8)> = self.list.iter().map(|s| s.key()).collect();
            seen.insert(key);
            self.seen = Some(seen);
        }
        true
    }

    /// Add a state and every state it reaches without taking a segment:
    /// entering a `**` (which may take none) after it.
    fn add(&mut self, state: State<'a>) {
        if !self.insert(state.key()) {
            return;
        }
        self.list.push(state);
        if let Some(globstar) = state.node().globstar.as_deref() {
            self.add(State::Globstar(globstar, false));
        }
    }

    fn clear(&mut self) {
        self.list.clear();
        self.seen = None;
    }
}

/// Add the session of every subscription whose pattern matches `segments`.
pub(super) fn find_matches(
    root: &TrieNode,
    segments: &[&str],
    signal_type: Option<SignalType>,
    address: &str,
    results: &mut HashSet<SessionId>,
) {
    let mut current = States::default();
    let mut next = States::default();
    current.add(State::At(root));

    for segment in segments {
        next.clear();
        for &state in &current.list {
            // A `**` takes this segment and stays open.
            if let State::Globstar(node, _) = state {
                next.add(State::Globstar(node, true));
            }
            // Or the pattern goes on past this node with the segment.
            let node = state.node();
            if let Some(child) = node.children.get(*segment) {
                next.add(State::At(child));
            }
            if let Some(wildcard) = node.wildcard.as_deref() {
                next.add(State::At(wildcard));
            }
        }
        if next.list.is_empty() {
            return;
        }
        std::mem::swap(&mut current, &mut next);
    }

    for &state in &current.list {
        collect_filtered(state.ending(), signal_type, address, results);
    }
}
