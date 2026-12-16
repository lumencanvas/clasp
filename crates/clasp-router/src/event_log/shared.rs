//! The cluster backend: a JetStream stream every pod appends to, and reads
//! through one consumer of its own.
//!
//! The consumer reads only the namespaces (first address segments) that
//! both the log's patterns and this pod's subscriptions can match, so with
//! namespace affinity at the load balancer a pod reads its share of the log
//! rather than all of it. A pod with no subscription the log covers runs no
//! consumer.
//!
//! When the subscriptions need a namespace the consumer does not read, it
//! is restarted on the new set (see [`SharedLog::restart`]): the events the
//! old consumer had not delivered yet are read up to the end of the stream
//! and delivered first, then the new consumer starts after that end. So the
//! namespaces read before stay gapless and in order, and a namespace read
//! from now on starts at the end of the stream. A CLASP SUBSCRIBE that needs
//! a new namespace waits for the restart (see [`SharedLog::covered`]), so it
//! gets every logged event appended after it is answered, and a resumable
//! one replays up to the point the consumer starts from. A subscription made
//! through the MQTT or OSC adapter or by a federation peer does not wait:
//! its first logged events can be missed until the restart is done.

use bytes::Bytes;
use clasp_bus::{BusResult, JetStreamLog, LogEntry};
use clasp_core::{address::Pattern, codec, Message, PublishMessage};
use futures::stream::{BoxStream, StreamExt};
use parking_lot::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::watch;
use tracing::debug;

use super::{LoggedEvent, Replay};
use crate::subscription::{NamespaceSet, Subscription};
use crate::SessionId;

/// Most namespaces a consumer names one by one; past this it reads all.
const MAX_NAMESPACES: usize = 128;

/// Longest a SUBSCRIBE waits for the consumer to read its namespace.
pub(crate) const COVER_WAIT: Duration = Duration::from_secs(2);

/// The live entries of a consumer.
pub(crate) type LiveEntries = BoxStream<'static, BusResult<LogEntry>>;

/// What this pod's consumer reads.
#[derive(Debug, Clone, PartialEq)]
enum Reading {
    /// A consumer reads these namespaces; none means no consumer runs.
    Ready(NamespaceSet),
    /// The consumer is being restarted.
    Restarting,
}

pub(crate) struct SharedLog {
    log: Arc<JetStreamLog>,
    /// The sequence of the newest event this router has delivered. Locked
    /// while an event is delivered, so a catch-up that reads it knows every
    /// later event goes through the session's hold. `None` until the router
    /// is first served.
    live: Mutex<Option<u64>>,
    /// Message ids for appends, so the stream drops a retried one.
    next_id: AtomicU64,
    instance: String,
    /// The namespaces the log's patterns can match.
    logged: NamespaceSet,
    reading: watch::Sender<Reading>,
    /// The name of the running consumer, deleted when it is replaced.
    consumer: Mutex<Option<String>>,
    /// Consumers made so far, for their names.
    consumers: AtomicU64,
}

impl SharedLog {
    pub(super) fn new(log: Arc<JetStreamLog>, patterns: &[Pattern]) -> Self {
        Self {
            log,
            live: Mutex::new(None),
            next_id: AtomicU64::new(1),
            instance: uuid::Uuid::new_v4().simple().to_string(),
            logged: NamespaceSet::of_all(patterns),
            reading: watch::Sender::new(Reading::Ready(NamespaceSet::none())),
            consumer: Mutex::new(None),
            consumers: AtomicU64::new(0),
        }
    }

    pub(super) fn last_seq(&self) -> u64 {
        self.live.lock().unwrap_or(0)
    }

    /// Note where the stream is, the first time the router is served, so
    /// the consumer starts there.
    pub(crate) async fn open(&self) -> Result<(), String> {
        if self.live.lock().is_some() {
            return Ok(());
        }
        let bounds = self.log.bounds().await.map_err(|e| e.to_string())?;
        self.live.lock().get_or_insert(bounds.last);
        Ok(())
    }

    /// Append an event published on this router. It is delivered, here and
    /// on every other pod, when the consumers read it back.
    pub(crate) async fn append(
        &self,
        publish: &PublishMessage,
        frame: Bytes,
        author: &str,
    ) -> Result<u64, String> {
        let address = clasp_core::Address::parse(&publish.address).map_err(|e| e.to_string())?;
        let subject = clasp_bus::publish_subject(self.log.subject_root(), &address);
        let id = format!(
            "{}:{}",
            self.instance,
            self.next_id.fetch_add(1, Ordering::Relaxed)
        );
        self.log
            .append(&subject, frame, &id, author)
            .await
            .map_err(|e| e.to_string())
    }

    /// The namespaces the consumer should read while this pod's
    /// subscriptions can match `held`: those the log covers too, or all of
    /// them past [`MAX_NAMESPACES`].
    pub(crate) fn wanted(&self, held: &NamespaceSet) -> NamespaceSet {
        match held.intersection(&self.logged) {
            NamespaceSet::Only(names) if names.len() > MAX_NAMESPACES => NamespaceSet::All,
            set => set,
        }
    }

    /// The stream subjects of `set`: each namespace's own address and
    /// everything under it, two subjects NATS does not count as overlapping.
    fn subjects(&self, set: &NamespaceSet) -> Vec<String> {
        let root = self.log.subject_root();
        let everything = || vec![format!("{root}.>")];
        let NamespaceSet::Only(names) = set else {
            return everything();
        };
        let mut subjects = Vec::with_capacity(names.len() * 2);
        for name in names {
            let Ok(address) = clasp_core::Address::parse(&format!("/{name}")) else {
                return everything();
            };
            let subject = clasp_bus::publish_subject(root, &address);
            subjects.push(format!("{subject}.>"));
            subjects.push(subject);
        }
        subjects
    }

    /// Start this pod's consumer again, on what `held` returns, and return
    /// the namespaces it reads with its entries (none when it reads none).
    /// `reading` is what the previous consumer read: its events after the
    /// last one delivered are read up to the end of the stream and handed
    /// to `deliver` first, and the new consumer starts after that end.
    ///
    /// Called by the consumer task only, once it has dropped the previous
    /// consumer's entries. On an error the previous consumer is still the
    /// one whose events are owed: call again with the same `reading`.
    pub(crate) async fn restart(
        &self,
        reading: &NamespaceSet,
        held: impl FnOnce() -> NamespaceSet,
        mut deliver: impl FnMut(&LogEntry),
    ) -> Result<(NamespaceSet, Option<LiveEntries>), String> {
        // Until the new consumer is ready no SUBSCRIBE counts on one. One
        // that saw the old consumer reading its namespace took that
        // namespace before `held` runs below, so the new consumer reads it
        // too.
        self.reading.send_replace(Reading::Restarting);
        let replaced = self.consumer.lock().take();
        if let Some(name) = replaced {
            // Otherwise the server keeps it until it has been idle 30 s.
            if let Err(e) = self.log.end_live(&name).await {
                debug!("Event log consumer {} not deleted: {}", name, e);
            }
        }
        let wanted = self.wanted(&held());
        let end = self.log.bounds().await.map_err(|e| e.to_string())?.last;
        let delivered = self.last_seq();
        if !reading.is_empty() && end > delivered {
            let owed = self
                .log
                .read(delivered, end, &self.subjects(reading))
                .await
                .map_err(|e| e.to_string())?;
            for entry in &owed {
                deliver(entry);
            }
        }
        {
            let mut live = self.live.lock();
            *live = Some(live.unwrap_or(0).max(end));
        }
        let entries = if wanted.is_empty() {
            None
        } else {
            let name = format!(
                "clasp-{}-{}",
                self.instance,
                self.consumers.fetch_add(1, Ordering::Relaxed)
            );
            let entries = self
                .log
                .live_on(end, &self.subjects(&wanted), &name)
                .await
                .map_err(|e| e.to_string())?;
            *self.consumer.lock() = Some(name);
            Some(entries.boxed())
        };
        debug!("Event log consumer reads {:?} after {}", wanted, end);
        self.reading.send_replace(Reading::Ready(wanted.clone()));
        Ok((wanted, entries))
    }

    /// Whether the consumer reads every namespace `pattern` can match that
    /// the log covers, waiting up to `wait` for a restart that makes it.
    pub(crate) async fn covered(&self, pattern: &Pattern, wait: Duration) -> bool {
        let needed = NamespaceSet::of(pattern).intersection(&self.logged);
        if needed.is_empty() {
            return true;
        }
        let mut reading = self.reading.subscribe();
        let ready = reading.wait_for(|r| matches!(r, Reading::Ready(set) if set.covers(&needed)));
        let covered = matches!(tokio::time::timeout(wait, ready).await, Ok(Ok(_)));
        covered
    }

    /// Deliver one event read from the stream through `deliver`, under the
    /// live lock. An event at or below the last one delivered (a consumer
    /// that was recreated) is skipped, as is one that does not decode.
    pub(crate) fn deliver<R>(
        &self,
        entry: &LogEntry,
        deliver: impl FnOnce(&LoggedEvent, &PublishMessage) -> R,
    ) -> Option<R> {
        let (publish, event) = Self::decode(entry)?;
        let mut live = self.live.lock();
        if live.is_some_and(|l| entry.seq <= l) {
            return None;
        }
        *live = Some(entry.seq);
        Some(deliver(&event, &publish))
    }

    fn decode(entry: &LogEntry) -> Option<(PublishMessage, LoggedEvent)> {
        let Ok((Message::Publish(publish), _)) = codec::decode(&entry.payload) else {
            return None;
        };
        let author = entry.author.as_deref().unwrap_or_default();
        let event = LoggedEvent::new(entry.seq, &publish, author).ok()?;
        Some((publish, event))
    }

    pub(super) async fn read_after(
        &self,
        cursor: u64,
        subscription: &Subscription,
        reader: &SessionId,
    ) -> Result<Replay, String> {
        // Everything after this goes through the session's hold.
        let through = self.last_seq();
        let bounds = self.log.bounds().await.map_err(|e| e.to_string())?;
        // A cursor beyond the stream means the stream was reset under it.
        let reset = cursor > bounds.last;
        let expired = reset || (cursor > 0 && cursor + 1 < bounds.first);
        let after = if reset { 0 } else { cursor };
        let interest =
            clasp_bus::subscribe_interest(self.log.subject_root(), subscription.pattern.address());
        let entries = self
            .log
            .read(after, through, &interest.subjects)
            .await
            .map_err(|e| e.to_string())?;
        let events = entries
            .iter()
            .filter_map(|entry| Self::decode(entry).map(|(_, event)| event))
            .filter(|e| &e.author != reader)
            .filter(|e| subscription.matches(&e.address, Some(e.signal)))
            .collect();
        Ok(Replay {
            events,
            through,
            expired,
        })
    }
}
