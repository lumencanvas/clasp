//! Which value a Z-Wave JS UI topic is. Its gateway names a value's topic
//! one of two ways, by its settings: `ValueID` topics
//! (`[<loc>/]<node>/<cc>/<endpoint>/<property>[/<key>]`, the node by id or
//! name) or named topics (`[<loc>/]<node>/<class>/endpoint_<n>/<property
//! name>[/<key>]`). Both are known here from the node list, so the
//! gateway's settings do not have to be told.

use std::collections::HashMap;

use super::nodes::{Node, Val};

/// A topic segment as the gateway makes it: spaces as `_`, and nothing
/// but letters, digits, `-`, `_`, `/` and Latin-1 letters kept.
pub fn sanitize(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_whitespace() { '_' } else { c })
        .filter(|c| {
            c.is_ascii_alphanumeric()
                || matches!(c, '-' | '_' | '/')
                || matches!(*c as u32, 0xC0..=0xD6 | 0xD8..=0xF6 | 0xF8..=0xFF)
        })
        .collect()
}

/// A property as the gateway puts it in a topic: `/` as `-`.
fn part(text: &str) -> String {
    sanitize(&text.replace('/', "-"))
}

/// The node's names in topics: its id, its name, `nodeID_<id>`.
pub fn node_names(node: &Node) -> Vec<String> {
    let mut names = vec![node.id.to_string(), format!("nodeID_{}", node.id)];
    if !node.name.is_empty() {
        names.push(sanitize(&node.name));
    }
    names
}

/// A named topic's node, endpoint, and what follows the endpoint.
type NamedKey = (String, u64, String);

/// A value a named topic may be: its node, its key, its class's words.
type Candidate = (u64, String, Vec<String>);

/// Every topic (after the prefix) a node's values may come on.
#[derive(Clone, Default, Debug)]
pub struct Topics {
    /// `ValueID` topics, exactly.
    exact: HashMap<String, (u64, String)>,
    /// Named topics by node, endpoint and what follows, with the class
    /// name's words to choose between values that share the rest.
    named: HashMap<NamedKey, Vec<Candidate>>,
    /// Nodes by their names in topics.
    nodes: HashMap<String, u64>,
}

impl Topics {
    pub fn new<'a>(nodes: impl Iterator<Item = &'a Node>) -> Topics {
        let mut topics = Topics::default();
        for node in nodes {
            topics.add_node(node);
        }
        topics
    }

    pub fn add_node(&mut self, node: &Node) {
        let names = node_names(node);
        for name in &names {
            self.nodes.insert(name.clone(), node.id);
        }
        for val in node.values.values() {
            self.add_value(node, &names, val);
        }
    }

    pub fn add_value(&mut self, node: &Node, names: &[String], val: &Val) {
        let tail = |property: &str| match &val.property_key {
            Some(key) => format!("{}/{}", part(property), part(key)),
            None => part(property),
        };
        let locs: Vec<String> = if node.loc.is_empty() {
            vec![String::new()]
        } else {
            vec![String::new(), format!("{}/", sanitize(&node.loc))]
        };
        let rest = format!("{}/{}/{}", val.cc, val.endpoint, tail(&val.property));
        for loc in &locs {
            for name in names {
                let topic = format!("{loc}{name}/{rest}");
                self.exact.insert(topic, (node.id, val.key.clone()));
            }
        }
        let named_node = if node.name.is_empty() {
            format!("nodeID_{}", node.id)
        } else {
            sanitize(&node.name)
        };
        let property = val.property_name.as_deref().unwrap_or(&val.property);
        self.named
            .entry((named_node, val.endpoint, tail(property)))
            .or_default()
            .push((node.id, val.key.clone(), words(&val.cc_name)));
    }

    /// The node a node topic (`[<loc>/]<node>/<what>`) is about.
    pub fn node(&self, segments: &[&str]) -> Option<u64> {
        let name = segments.get(segments.len().checked_sub(2)?)?;
        self.nodes.get(*name).copied()
    }

    /// The node and value key `topic` (after the prefix) is.
    pub fn value(&self, topic: &str) -> Option<(u64, String)> {
        if let Some(found) = self.exact.get(topic) {
            return Some(found.clone());
        }
        let segments: Vec<&str> = topic.split('/').collect();
        let at = segments.iter().position(|s| {
            s.strip_prefix("endpoint_")
                .is_some_and(|n| n.parse::<u64>().is_ok())
        })?;
        if at < 2 || at + 1 >= segments.len() {
            return None;
        }
        let endpoint: u64 = segments[at]["endpoint_".len()..].parse().ok()?;
        let key = (
            segments[at - 2].to_string(),
            endpoint,
            segments[at + 1..].join("/"),
        );
        let found = self.named.get(&key)?;
        let class = words(segments[at - 1]);
        let chosen = found
            .iter()
            .find(|(_, _, w)| *w == class)
            .or_else(|| found.first())?;
        Some((chosen.0, chosen.1.clone()))
    }
}

/// A class name's words, lower case and sorted: `Multilevel Switch` and
/// `switch_multilevel` are the same class.
fn words(name: &str) -> Vec<String> {
    let mut words: Vec<String> = name
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect();
    words.sort();
    words
}
