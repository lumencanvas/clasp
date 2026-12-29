//! The data sets heard: each writer's fields at their addresses, their
//! last values and qualities, and what the gateway publishes when a
//! message comes or a writer goes quiet.

use clasp_core::Value;
use opcua_pubsub::{DataSetMetaData, StatusCode};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use super::values;

/// How long a writer heard once may be silent before it is in doubt.
const FIRST_STALE: Duration = Duration::from_secs(10);
/// The least time a writer may be silent before it is in doubt.
const LEAST_STALE: Duration = Duration::from_secs(1);

/// A data set's metadata, from its publisher or the settings.
#[derive(Clone, Debug, PartialEq)]
pub struct Known {
    pub metadata: DataSetMetaData,
    /// Each field's unit, in the fields' order.
    pub units: Vec<Option<String>>,
}

impl Known {
    pub fn of(metadata: DataSetMetaData) -> Known {
        let units = metadata.fields.iter().map(|f| f.unit()).collect();
        Known { metadata, units }
    }
}

/// A writer: by its publisher and its id, or (from JSON that gives no id)
/// its name.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Key {
    pub publisher: String,
    pub writer: String,
}

impl Key {
    pub fn new(publisher: impl Into<String>, writer: impl ToString) -> Key {
        Key {
            publisher: publisher.into(),
            writer: writer.to_string(),
        }
    }
}

/// Where a value goes in its data set.
pub enum Slot {
    Index(usize),
    Name(String),
}

/// A field's value as it came.
pub struct Reading {
    pub value: Value,
    pub status: Option<StatusCode>,
    pub datatype: Option<&'static str>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A key frame: every field.
    Data,
    /// A delta frame: the fields that changed.
    Delta,
    Event,
    KeepAlive,
}

/// What one data set message says.
pub struct Sample {
    pub kind: Kind,
    pub sequence: Option<u32>,
    /// How many sequence numbers there are before they start over.
    pub wrap: u64,
    pub status: Option<StatusCode>,
    /// The writer's name, when the message gives it.
    pub name: Option<String>,
    pub fields: Vec<(Slot, Reading)>,
}

/// What to publish.
#[derive(Debug, PartialEq)]
pub enum Out {
    Set(String, Value),
    Event(String, Value),
}

pub struct Field {
    pub name: String,
    pub address: String,
    pub datatype: Option<&'static str>,
    pub unit: Option<String>,
    pub description: Option<String>,
    pub last: Option<Value>,
    /// Why the field's own status is not good, and whether its value was
    /// published all the same (uncertain).
    own: Option<(String, bool)>,
    /// The quality published.
    pub quality: Option<String>,
}

pub struct Writer {
    pub folder: String,
    pub fields: Vec<Field>,
    pub seen: Instant,
    pub interval: Option<Duration>,
    sequence: Option<u32>,
    pub stale: bool,
}

impl Writer {
    fn quality(&self, field: &Field, stale_for: Option<Duration>) -> Option<(String, bool)> {
        if field.own.as_ref().is_some_and(|(_, doubt)| !doubt) {
            return field.own.clone();
        }
        if self.stale {
            let secs = stale_for.map_or(0, |d| d.as_secs().max(1));
            return Some((format!("uncertain: nothing heard for {secs} s"), true));
        }
        field.own.clone()
    }
}

/// Every writer heard.
pub struct Sets {
    namespace: String,
    stale_after: Option<Duration>,
    pub writers: HashMap<Key, Writer>,
    pub known: HashMap<Key, Known>,
    folders: HashMap<String, Key>,
    pub out: Vec<Out>,
    /// Something announced has changed.
    pub announce: bool,
    pub messages: u64,
    /// Messages a sequence number says were lost.
    pub lost: u64,
    /// Messages dropped as repeated or late.
    pub late: u64,
}

impl Sets {
    pub fn new(namespace: &str, stale_after: Option<Duration>, known: HashMap<Key, Known>) -> Sets {
        Sets {
            namespace: namespace.to_string(),
            stale_after,
            writers: HashMap::new(),
            known,
            folders: HashMap::new(),
            out: Vec::new(),
            announce: false,
            messages: 0,
            lost: 0,
            late: 0,
        }
    }

    /// A data set's metadata: its writer's fields are named again.
    pub fn describe(&mut self, key: Key, known: Known) {
        if self.known.get(&key) == Some(&known) {
            return;
        }
        self.known.insert(key.clone(), known);
        if let Some(old) = self.writers.remove(&key) {
            self.folders.remove(&old.folder);
            let mut writer = self.writer(&key, None, old.seen);
            writer.interval = old.interval;
            writer.sequence = old.sequence;
            self.writers.insert(key, writer);
            self.announce = true;
        }
    }

    /// A new writer, with its fields from its metadata when known.
    fn writer(&mut self, key: &Key, name: Option<&str>, now: Instant) -> Writer {
        let known = self.known.get(key);
        let dataset = known
            .map(|k| k.metadata.name.as_str())
            .filter(|n| !n.trim().is_empty())
            .or(name.filter(|n| !n.trim().is_empty()));
        let top = format!("{}/{}", self.namespace, top_segment(&key.publisher));
        let mut folder = format!("{top}/{}", segment(dataset.unwrap_or(&key.writer)));
        if self.folders.get(&folder).is_some_and(|k| k != key) {
            folder = format!("{top}/{}", segment(&key.writer));
        }
        if self.folders.get(&folder).is_some_and(|k| k != key) {
            folder = format!("{top}/w{}", segment(&key.writer));
        }
        self.folders.insert(folder.clone(), key.clone());
        let mut writer = Writer {
            folder,
            fields: Vec::new(),
            seen: now,
            interval: None,
            sequence: None,
            stale: false,
        };
        if let Some(known) = known {
            for (i, f) in known.metadata.fields.iter().enumerate() {
                add(&mut writer, &f.name, i);
                let field = writer.fields.last_mut().expect("added");
                field.datatype = values::datatype(f.builtin, f.value_rank);
                field.unit = known.units.get(i).cloned().flatten();
                field.description = f.description.text.clone().filter(|d| !d.is_empty());
            }
        }
        self.announce = true;
        writer
    }

    /// Take one data set message from the writer `key`.
    pub fn take(&mut self, key: &Key, sample: Sample, now: Instant) {
        self.messages += 1;
        if !self.writers.contains_key(key) {
            let writer = self.writer(key, sample.name.as_deref(), now);
            self.writers.insert(key.clone(), writer);
        }
        let stale_for = self.stale_for(key);
        let writer = self.writers.get_mut(key).expect("present");
        let gap = now.saturating_duration_since(writer.seen);
        if gap > Duration::ZERO {
            writer.interval = Some(match writer.interval {
                None => gap,
                Some(i) => (i * 4 + gap) / 5,
            });
        }
        writer.seen = now;
        let was_stale = std::mem::take(&mut writer.stale);
        if sample.kind != Kind::KeepAlive {
            if let (Some(s), Some(prev)) = (sample.sequence, writer.sequence) {
                let wrap = sample.wrap.max(2);
                let ahead = (u64::from(s) + wrap - (u64::from(prev) + 1) % wrap) % wrap;
                if ahead >= wrap / 2 {
                    // Repeated, or older than the last: dropped.
                    self.late += 1;
                    if was_stale {
                        self.requalify(key, stale_for);
                    }
                    return;
                }
                self.lost += ahead;
            }
            if sample.sequence.is_some() {
                writer.sequence = sample.sequence;
            }
        }
        match sample.kind {
            Kind::KeepAlive => {}
            Kind::Event => {
                let map = sample
                    .fields
                    .into_iter()
                    .map(|(slot, r)| {
                        let name = match slot {
                            Slot::Name(n) => n,
                            Slot::Index(i) => self.field_name(key, i),
                        };
                        (name, r.value)
                    })
                    .collect();
                let folder = self.writers[key].folder.clone();
                self.out.push(Out::Event(folder, Value::Map(map)));
            }
            Kind::Data | Kind::Delta => {
                for (slot, reading) in sample.fields {
                    let index = self.slot(key, slot);
                    self.apply(key, index, reading, sample.status);
                }
            }
        }
        if was_stale {
            self.requalify(key, stale_for);
        }
    }

    fn field_name(&self, key: &Key, index: usize) -> String {
        self.known
            .get(key)
            .and_then(|k| k.metadata.fields.get(index))
            .map_or_else(|| format!("field{index}"), |f| f.name.clone())
    }

    /// The field a value goes to, added when new.
    fn slot(&mut self, key: &Key, slot: Slot) -> usize {
        let writer = self.writers.get_mut(key).expect("present");
        match slot {
            Slot::Index(i) => {
                // A RawData or delta field past what is known: by number.
                let i = i.min(opcua_pubsub::MOST_FIELDS);
                while writer.fields.len() <= i {
                    let n = writer.fields.len();
                    add(writer, &format!("field{n}"), n);
                    self.announce = true;
                }
                i
            }
            Slot::Name(name) => {
                if let Some(i) = writer.fields.iter().position(|f| f.name == name) {
                    return i;
                }
                let n = writer.fields.len();
                add(writer, &name, n);
                self.announce = true;
                n
            }
        }
    }

    fn apply(&mut self, key: &Key, index: usize, reading: Reading, message: Option<StatusCode>) {
        let stale_for = self.stale_for(key);
        let writer = self.writers.get_mut(key).expect("present");
        let field = &mut writer.fields[index];
        let status = reading.status.or(message).filter(|s| !s.is_good());
        field.own = status.map(|s| (values::quality(s), !s.is_bad()));
        let bad = status.is_some_and(|s| s.is_bad());
        if field.datatype.is_none() && !bad && reading.value != Value::Null {
            field.datatype = Some(
                reading
                    .datatype
                    .unwrap_or_else(|| values::datatype_of(&reading.value)),
            );
            self.announce = true;
        }
        let field = &mut self.writers.get_mut(key).expect("present").fields[index];
        if !bad && field.last.as_ref() != Some(&reading.value) {
            field.last = Some(reading.value.clone());
            let address = field.address.clone();
            self.out.push(Out::Set(address, reading.value));
        }
        self.qualify(key, index, stale_for);
    }

    /// Publish field `index`'s quality when it has changed.
    fn qualify(&mut self, key: &Key, index: usize, stale_for: Option<Duration>) {
        let writer = &self.writers[key];
        let quality = writer
            .quality(&writer.fields[index], stale_for)
            .map(|(q, _)| q);
        let field = &writer.fields[index];
        if field.quality == quality {
            return;
        }
        let at = self.quality_address(&field.address);
        let field = &mut self.writers.get_mut(key).expect("present").fields[index];
        field.quality = quality.clone();
        self.out
            .push(Out::Set(at, quality.map_or(Value::Null, Value::String)));
    }

    fn requalify(&mut self, key: &Key, stale_for: Option<Duration>) {
        for i in 0..self.writers[key].fields.len() {
            self.qualify(key, i, stale_for);
        }
    }

    /// How long writer `key` may be silent: as set, or three times how
    /// often it comes; `None` when it is never in doubt.
    fn stale_for(&self, key: &Key) -> Option<Duration> {
        match self.stale_after {
            Some(Duration::ZERO) => None,
            Some(after) => Some(after),
            None => Some(
                self.writers
                    .get(key)
                    .and_then(|w| w.interval)
                    .map_or(FIRST_STALE, |i| (i * 3).max(LEAST_STALE)),
            ),
        }
    }

    /// Writers silent too long: their fields are uncertain.
    pub fn check(&mut self, now: Instant) {
        let quiet: Vec<(Key, Option<Duration>)> = self
            .writers
            .iter()
            .filter(|(_, w)| !w.stale)
            .filter_map(|(k, w)| {
                let after = self.stale_for(k)?;
                (now.saturating_duration_since(w.seen) >= after).then(|| (k.clone(), Some(after)))
            })
            .collect();
        for (key, after) in quiet {
            self.writers.get_mut(&key).expect("present").stale = true;
            self.requalify(&key, after);
        }
    }

    /// Fields whose value is not published (bad), and those whose is but
    /// in doubt, by address under the namespace.
    pub fn counts(&self) -> (usize, Vec<String>) {
        let mut bad = 0;
        let mut doubt = Vec::new();
        for writer in self.writers.values() {
            for field in &writer.fields {
                match field.own.as_ref() {
                    Some((_, false)) => bad += 1,
                    _ if writer.stale || field.own.is_some() => {
                        doubt.push(self.relative(&field.address).to_string())
                    }
                    _ => {}
                }
            }
        }
        doubt.sort();
        (bad, doubt)
    }

    pub fn fields(&self) -> usize {
        self.writers.values().map(|w| w.fields.len()).sum()
    }

    pub fn publishers(&self) -> usize {
        self.writers
            .keys()
            .map(|k| &k.publisher)
            .collect::<HashSet<_>>()
            .len()
    }

    fn relative<'a>(&self, address: &'a str) -> &'a str {
        address
            .strip_prefix(self.namespace.as_str())
            .map_or(address, |a| a.trim_start_matches('/'))
    }

    fn quality_address(&self, address: &str) -> String {
        format!("{}/_quality/{}", self.namespace, self.relative(address))
    }
}

/// Add a field named `name` to `writer`, at an address of its own.
fn add(writer: &mut Writer, name: &str, index: usize) {
    let mut address = format!("{}/{}", writer.folder, segment(name));
    if writer.fields.iter().any(|f| f.address == address) {
        address = format!("{}/field{index}", writer.folder);
    }
    writer.fields.push(Field {
        name: name.to_string(),
        address,
        datatype: None,
        unit: None,
        description: None,
        last: None,
        own: None,
        quality: None,
    });
}

/// A name as one address segment: letters, digits, `_`, `-` and `.` kept
/// as they are, anything else `_`.
pub(super) fn segment(name: &str) -> String {
    crate::mqtt::names::segment(name)
}

/// A publisher's segment, which must not look like `_status`.
fn top_segment(publisher: &str) -> String {
    let s = segment(publisher);
    if s.starts_with('_') {
        format!("p{s}")
    } else {
        s
    }
}

#[cfg(test)]
#[path = "sets_tests.rs"]
mod tests;
