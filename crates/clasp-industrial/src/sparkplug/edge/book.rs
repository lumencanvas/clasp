//! The metrics an edge node has, shared with srad's node task, which
//! builds each birth from them and hands over the commands a host sends.

use async_trait::async_trait;
use clasp_core::Value;
use srad_eon::{
    BirthInitializer, BirthMetricDetails, MessageMetrics, MetricManager, MetricToken, NodeHandle,
    NodeMetricManager, PublishMetric,
};
use srad_types::{traits, MetricId, MetricValue, PropertySet};
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, MutexGuard};
use tokio::sync::mpsc::UnboundedSender;
use tracing::warn;

use super::kind::{Kind, Typed};

/// A metric of the node.
pub(super) struct Entry {
    /// The param it is.
    pub address: String,
    pub kind: Kind,
    /// What the router holds.
    pub value: Value,
    /// Counts the changes of `value`.
    pub version: u64,
    /// The version the network has, from a birth or DATA.
    pub out: u64,
    /// From the last birth that had it.
    pub token: Option<Token>,
}

/// What a value change means for the node.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Change {
    /// It goes out as DATA.
    Data,
    /// A new metric, or a new type: the node must be born again.
    Birth,
    /// Nothing yet: a null for a metric with no type.
    None,
}

/// The node's metrics by name, and what the births made of them.
#[derive(Default)]
pub(super) struct Book {
    pub entries: BTreeMap<String, Entry>,
    /// Alias to name, from the last birth.
    pub aliases: HashMap<u64, String>,
    pub births: u64,
    /// Born with the `readOnly` property.
    pub read_only: bool,
}

impl Book {
    /// Take the router's value of the metric `name`.
    pub fn take(&mut self, name: &str, address: &str, value: Value) -> Change {
        let wanted = Kind::of(&value);
        match self.entries.get_mut(name) {
            Some(entry) => {
                let kind = wanted.map_or(entry.kind, |w| entry.kind.with(w));
                entry.value = value;
                entry.version += 1;
                if kind == entry.kind {
                    Change::Data
                } else {
                    entry.kind = kind;
                    Change::Birth
                }
            }
            None => {
                let Some(kind) = wanted else {
                    return Change::None;
                };
                self.entries.insert(
                    name.to_string(),
                    Entry {
                        address: address.to_string(),
                        kind,
                        value,
                        version: 1,
                        out: 0,
                        token: None,
                    },
                );
                Change::Birth
            }
        }
    }

    /// The changes the network does not have, as DATA, with the version
    /// each carries. A null is left for the next birth to say, as DATA
    /// cannot.
    pub fn data(&self) -> (Vec<PublishMetric>, Vec<(String, u64)>) {
        let mut metrics = Vec::new();
        let mut versions = Vec::new();
        for (name, entry) in &self.entries {
            if entry.version <= entry.out {
                continue;
            }
            let Some(token) = &entry.token else { continue };
            let Some(publish) = entry
                .kind
                .encode(&entry.value)
                .and_then(|v| token.publish(v))
            else {
                continue;
            };
            metrics.push(publish);
            versions.push((name.clone(), entry.version));
        }
        (metrics, versions)
    }

    /// The network has these versions now.
    pub fn sent(&mut self, versions: Vec<(String, u64)>) {
        for (name, version) in versions {
            if let Some(entry) = self.entries.get_mut(&name) {
                entry.out = entry.out.max(version);
            }
        }
    }

    /// The name a command's metric has.
    pub fn name_of(&self, id: MetricId) -> Option<String> {
        match id {
            MetricId::Alias(alias) => self.aliases.get(&alias).cloned(),
            MetricId::Name(name) => self.entries.contains_key(&name).then_some(name),
        }
    }

    /// Register every metric for a birth.
    fn birth(&mut self, bi: &mut BirthInitializer) {
        self.births += 1;
        let mut properties = PropertySet::new();
        if self.read_only {
            let _ = properties.insert("readOnly", Some(true));
        }
        let Book {
            entries, aliases, ..
        } = self;
        aliases.clear();
        for (name, entry) in entries.iter_mut() {
            let value = entry.kind.encode(&entry.value);
            match born(bi, name, entry.kind, value, &properties) {
                Ok(token) => {
                    if let MetricId::Alias(alias) = token.id() {
                        aliases.insert(*alias, name.clone());
                    }
                    entry.token = Some(token);
                    entry.out = entry.version;
                }
                Err(e) => {
                    warn!("sparkplug edge: metric {name} left out of the birth: {e:?}");
                    entry.token = None;
                }
            }
        }
    }
}

/// A command from a host to one metric.
pub(super) struct Wrote {
    /// None when the alias is not one the node gave.
    pub name: Option<String>,
    pub what: String,
    pub value: Option<MetricValue>,
}

/// What srad asks for a birth, and gives commands to.
#[derive(Clone)]
pub(super) struct Metrics {
    pub book: Arc<Mutex<Book>>,
    pub wrote: UnboundedSender<Wrote>,
}

/// The book, even after a panic elsewhere held it.
pub(super) fn lock(book: &Mutex<Book>) -> MutexGuard<'_, Book> {
    book.lock().unwrap_or_else(|e| e.into_inner())
}

impl MetricManager for Metrics {
    fn initialise_birth(&self, bi: &mut BirthInitializer) {
        lock(&self.book).birth(bi);
    }
}

#[async_trait]
impl NodeMetricManager for Metrics {
    async fn on_ncmd(&self, _node: NodeHandle, metrics: MessageMetrics) {
        for metric in metrics {
            let what = match &metric.id {
                MetricId::Alias(alias) => format!("alias {alias}"),
                MetricId::Name(name) => name.clone(),
            };
            let name = lock(&self.book).name_of(metric.id);
            let _ = self.wrote.send(Wrote {
                name,
                what,
                value: metric.value,
            });
        }
    }
}

/// One metric of a birth, born with `value` (null when none).
fn one<T: traits::MetricValue>(
    bi: &mut BirthInitializer,
    name: &str,
    kind: Kind,
    value: Option<T>,
    properties: &PropertySet,
) -> Result<MetricToken<T>, String> {
    let details = match value {
        Some(v) => {
            BirthMetricDetails::new_with_initial_value_explicit_type(name, v, kind.datatype())
        }
        None => BirthMetricDetails::<T>::new_without_initial_value(name, kind.datatype()),
    }
    .map_err(|e| format!("{e:?}"))?;
    bi.register_metric(details.with_properties(properties.clone()))
        .map_err(|e| format!("{e:?}"))
}

/// The handle a birth gives a metric, which its DATA needs: one Rust type
/// for each kind.
macro_rules! tokens {
    ($($kind:ident: $t:ty),* $(,)?) => {
        pub(super) enum Token {
            $($kind(MetricToken<$t>)),*
        }

        impl Token {
            pub fn id(&self) -> &MetricId {
                match self {
                    $(Token::$kind(t) => &t.id),*
                }
            }

            /// `value` as DATA, if it is of this metric's kind.
            pub fn publish(&self, value: Typed) -> Option<PublishMetric> {
                match (self, value) {
                    $((Token::$kind(t), Typed::$kind(v)) => Some(t.create_publish_metric(Some(v))),)*
                    _ => None,
                }
            }
        }

        fn born(
            bi: &mut BirthInitializer,
            name: &str,
            kind: Kind,
            value: Option<Typed>,
            properties: &PropertySet,
        ) -> Result<Token, String> {
            match kind {
                $(Kind::$kind => {
                    let value = match value {
                        Some(Typed::$kind(v)) => Some(v),
                        _ => None,
                    };
                    Ok(Token::$kind(one(bi, name, kind, value, properties)?))
                })*
            }
        }
    };
}

tokens!(
    Int: i64,
    Float: f64,
    Bool: bool,
    Text: String,
    Bytes: Vec<u8>,
    Ints: Vec<i64>,
    Floats: Vec<f64>,
    Bools: Vec<bool>,
    Texts: Vec<String>,
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_metric_or_a_new_type_needs_a_birth_and_a_change_does_not() {
        let mut book = Book::default();
        assert_eq!(book.take("speed", "/e/speed", Value::Int(3)), Change::Birth);
        assert_eq!(book.take("speed", "/e/speed", Value::Int(4)), Change::Data);
        assert_eq!(
            book.take("speed", "/e/speed", Value::Float(4.5)),
            Change::Birth
        );
        assert_eq!(book.entries["speed"].kind, Kind::Float);
        assert_eq!(book.take("speed", "/e/speed", Value::Int(5)), Change::Data);
        assert_eq!(book.take("speed", "/e/speed", Value::Null), Change::Data);
        assert_eq!(book.take("mode", "/e/mode", Value::Null), Change::None);
        assert!(!book.entries.contains_key("mode"));
    }

    #[test]
    fn nothing_goes_out_as_data_before_a_birth() {
        let mut book = Book::default();
        book.take("speed", "/e/speed", Value::Int(3));
        assert!(book.data().0.is_empty());
    }
}
