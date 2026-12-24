//! The namespaces (first address segments) this router's subscriptions can
//! match, counted as subscriptions come and go, so the consumer of a shared
//! event log reads only those namespaces (see `event_log::shared`).

// Read only by the shared event log; counted in every build.
#![cfg_attr(not(feature = "nats"), allow(dead_code))]

use clasp_core::address::Pattern;
use std::collections::{BTreeSet, HashMap};

/// What glob matching treats specially. A first segment with any of these
/// can match more than one namespace.
const GLOB: [char; 5] = ['*', '?', '[', '{', '\\'];

/// A set of namespaces, or every namespace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum NamespaceSet {
    All,
    Only(BTreeSet<String>),
}

impl NamespaceSet {
    pub(crate) fn none() -> Self {
        Self::Only(BTreeSet::new())
    }

    /// The namespaces `pattern` can match: its first segment, or every
    /// namespace when that segment is not a plain name.
    pub(crate) fn of(pattern: &Pattern) -> Self {
        match pattern.address().segments().first() {
            Some(first) if !first.contains(GLOB) => Self::Only(BTreeSet::from([first.clone()])),
            _ => Self::All,
        }
    }

    /// The namespaces any of `patterns` can match.
    pub(crate) fn of_all<'a>(patterns: impl IntoIterator<Item = &'a Pattern>) -> Self {
        let mut names = BTreeSet::new();
        for pattern in patterns {
            match Self::of(pattern) {
                Self::All => return Self::All,
                Self::Only(more) => names.extend(more),
            }
        }
        Self::Only(names)
    }

    pub(crate) fn is_empty(&self) -> bool {
        matches!(self, Self::Only(names) if names.is_empty())
    }

    /// Whether every namespace in `other` is in this set.
    pub(crate) fn covers(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::All, _) => true,
            (Self::Only(_), Self::All) => false,
            (Self::Only(mine), Self::Only(theirs)) => theirs.is_subset(mine),
        }
    }

    pub(crate) fn intersection(&self, other: &Self) -> Self {
        match (self, other) {
            (Self::All, set) | (set, Self::All) => set.clone(),
            (Self::Only(a), Self::Only(b)) => Self::Only(a.intersection(b).cloned().collect()),
        }
    }
}

/// The namespaces of the subscriptions held, each counted once per
/// subscription that needs it.
#[derive(Debug, Default)]
pub(crate) struct HeldNamespaces {
    /// Subscriptions that can match any namespace.
    all: usize,
    named: HashMap<String, usize>,
}

impl HeldNamespaces {
    /// Count a subscription with `pattern`. True if it needs a namespace
    /// that no other subscription held did.
    pub(crate) fn hold(&mut self, pattern: &Pattern) -> bool {
        let count = match NamespaceSet::of(pattern) {
            NamespaceSet::All => &mut self.all,
            NamespaceSet::Only(names) => {
                let name = names.into_iter().next().expect("one namespace");
                self.named.entry(name).or_insert(0)
            }
        };
        *count += 1;
        *count == 1
    }

    /// Stop counting a subscription with `pattern`.
    pub(crate) fn release(&mut self, pattern: &Pattern) {
        match NamespaceSet::of(pattern) {
            NamespaceSet::All => self.all = self.all.saturating_sub(1),
            NamespaceSet::Only(names) => {
                for name in names {
                    if let Some(count) = self.named.get_mut(&name) {
                        *count -= 1;
                        if *count == 0 {
                            self.named.remove(&name);
                        }
                    }
                }
            }
        }
    }

    /// The namespaces some subscription held can match.
    pub(crate) fn set(&self) -> NamespaceSet {
        if self.all > 0 {
            NamespaceSet::All
        } else {
            NamespaceSet::Only(self.named.keys().cloned().collect())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pattern(s: &str) -> Pattern {
        Pattern::compile(s).unwrap()
    }

    fn only(names: &[&str]) -> NamespaceSet {
        NamespaceSet::Only(names.iter().map(|n| n.to_string()).collect())
    }

    #[test]
    fn a_pattern_names_its_first_segment_unless_that_is_a_glob() {
        for (p, set) in [
            ("/chat/**", only(&["chat"])),
            ("/chat", only(&["chat"])),
            ("/chat/*/x", only(&["chat"])),
            ("/chat/{a,b}/*", only(&["chat"])),
            ("/**", NamespaceSet::All),
            ("/*/x", NamespaceSet::All),
            ("/ch*/x", NamespaceSet::All),
            ("/{chat,lights}/*", NamespaceSet::All),
            ("/ch?t/*", NamespaceSet::All),
            ("/[c]hat/*", NamespaceSet::All),
        ] {
            assert_eq!(NamespaceSet::of(&pattern(p)), set, "{p}");
        }
    }

    /// Every address a pattern matches is in the namespaces it names.
    #[test]
    fn a_pattern_matches_only_in_the_namespaces_it_names() {
        let addresses = ["/chat", "/chat/a", "/chat/a/b", "/chats/a", "/lights/1"];
        for p in [
            "/chat/**",
            "/chat",
            "/chat/*",
            "/chat/{a,b}/*",
            "/chat/**/b",
        ] {
            let p = pattern(p);
            let NamespaceSet::Only(names) = NamespaceSet::of(&p) else {
                panic!("{p:?} names one namespace");
            };
            for address in addresses {
                let first = address.split('/').nth(1).unwrap();
                if p.matches(address) {
                    assert!(names.contains(first), "{p:?} matches {address}");
                }
            }
        }
    }

    #[test]
    fn sets_cover_and_intersect() {
        let all = NamespaceSet::All;
        let ab = only(&["a", "b"]);
        let a = only(&["a"]);
        assert!(all.covers(&ab) && ab.covers(&a) && ab.covers(&NamespaceSet::none()));
        assert!(!a.covers(&ab) && !ab.covers(&all));
        assert_eq!(all.intersection(&ab), ab);
        assert_eq!(ab.intersection(&all), ab);
        assert_eq!(ab.intersection(&only(&["b", "c"])), only(&["b"]));
        assert!(a.intersection(&only(&["c"])).is_empty());
        assert_eq!(
            NamespaceSet::of_all([&pattern("/a/**"), &pattern("/b")]),
            ab
        );
        assert_eq!(
            NamespaceSet::of_all([&pattern("/a/**"), &pattern("/*/x")]),
            all
        );
    }

    #[test]
    fn held_namespaces_count_subscriptions() {
        let mut held = HeldNamespaces::default();
        assert!(held.hold(&pattern("/a/**")), "first in a");
        assert!(!held.hold(&pattern("/a/x")), "a again");
        assert!(held.hold(&pattern("/b/x")), "first in b");
        assert_eq!(held.set(), only(&["a", "b"]));

        held.release(&pattern("/a/**"));
        assert_eq!(held.set(), only(&["a", "b"]), "one left in a");
        held.release(&pattern("/a/x"));
        assert_eq!(held.set(), only(&["b"]));

        assert!(held.hold(&pattern("/**")));
        assert_eq!(held.set(), NamespaceSet::All);
        held.release(&pattern("/**"));
        assert_eq!(held.set(), only(&["b"]));
    }
}
