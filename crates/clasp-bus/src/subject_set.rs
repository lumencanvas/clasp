//! A set of NATS subscription subjects, asked which published subjects
//! they cover: what the server would deliver to a holder of the set.

use std::collections::HashMap;

/// NATS subscription subjects, matched as the server matches them: `*`
/// is exactly one token and a trailing `>` one or more.
#[derive(Debug, Default)]
pub struct SubjectSet {
    root: Node,
}

#[derive(Debug, Default)]
struct Node {
    /// Literal tokens and `*`.
    children: HashMap<String, Node>,
    /// A subject ends here with `>`.
    rest: bool,
    /// A subject ends here.
    end: bool,
}

impl SubjectSet {
    pub fn new() -> Self {
        Self::default()
    }

    /// Add a subscription subject.
    pub fn insert(&mut self, subject: &str) {
        let mut node = &mut self.root;
        for token in subject.split('.') {
            if token == ">" {
                node.rest = true;
                return;
            }
            node = node.children.entry(token.to_string()).or_default();
        }
        node.end = true;
    }

    /// Whether a signal published on the literal `subject` reaches a
    /// subscription in the set.
    pub fn covers(&self, subject: &str) -> bool {
        let tokens: Vec<&str> = subject.split('.').collect();
        covers(&self.root, &tokens)
    }
}

/// Whether the one subscription subject `subscription` covers the literal
/// `subject`, as [`SubjectSet::covers`] would for a set holding only it.
pub fn subject_covers(subscription: &str, subject: &str) -> bool {
    let mut tokens = subject.split('.');
    for pattern in subscription.split('.') {
        match (pattern, tokens.next()) {
            (">", next) => return next.is_some(),
            (_, None) => return false,
            ("*", Some(_)) => {}
            (literal, Some(token)) if literal == token => {}
            _ => return false,
        }
    }
    tokens.next().is_none()
}

fn covers(node: &Node, tokens: &[&str]) -> bool {
    let Some((token, rest)) = tokens.split_first() else {
        return node.end;
    };
    if node.rest {
        return true;
    }
    if let Some(next) = node.children.get(*token) {
        if covers(next, rest) {
            return true;
        }
    }
    match node.children.get("*") {
        Some(any) => covers(any, rest),
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::{subject_covers, SubjectSet};

    fn set(subjects: &[&str]) -> SubjectSet {
        let mut set = SubjectSet::new();
        for subject in subjects {
            set.insert(subject);
        }
        set
    }

    #[test]
    fn a_literal_covers_only_itself() {
        let set = set(&["clasp.a.b"]);
        assert!(set.covers("clasp.a.b"));
        assert!(!set.covers("clasp.a"));
        assert!(!set.covers("clasp.a.b.c"));
        assert!(!set.covers("clasp.a.c"));
    }

    #[test]
    fn a_star_is_one_token() {
        let set = set(&["clasp.*.b"]);
        assert!(set.covers("clasp.x.b"));
        assert!(!set.covers("clasp.b"));
        assert!(!set.covers("clasp.x.y.b"));
    }

    #[test]
    fn a_trailing_gt_is_one_or_more_tokens() {
        let set = set(&["clasp.a.>"]);
        assert!(set.covers("clasp.a.b"));
        assert!(set.covers("clasp.a.b.c"));
        assert!(!set.covers("clasp.a"));
        assert!(!set.covers("clasp.b.c"));
    }

    #[test]
    fn a_miss_on_one_branch_tries_the_other() {
        let set = set(&["clasp.a.x", "clasp.*.y"]);
        assert!(set.covers("clasp.a.y"));
        assert!(set.covers("clasp.a.x"));
        assert!(!set.covers("clasp.a.z"));
    }

    #[test]
    fn an_empty_set_covers_nothing() {
        assert!(!SubjectSet::new().covers("clasp.a"));
    }

    #[test]
    fn one_subject_covers_as_a_set_of_it_does() {
        let subjects = ["clasp.a.b", "clasp.*.b", "clasp.a.>", "clasp.>", ">"];
        let published = [
            "clasp",
            "clasp.a",
            "clasp.a.b",
            "clasp.x.b",
            "clasp.a.b.c",
            "clasp.b.c",
            "other.a",
        ];
        for subscription in subjects {
            let one = set(&[subscription]);
            for subject in published {
                assert_eq!(
                    subject_covers(subscription, subject),
                    one.covers(subject),
                    "{subscription} on {subject}"
                );
            }
        }
    }
}
