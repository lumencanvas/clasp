//! Event log for resumable subscriptions.
//!
//! Events published to an address that matches a configured replay pattern
//! are appended to a bounded in-memory ring and given a sequence number
//! before they are delivered. A subscription that asked for `resume` gets
//! them as LOGGED messages carrying that number. When it reconnects and
//! subscribes again with the highest number it saw, it first gets the
//! retained events it missed, then live ones, in sequence order.
//!
//! Guarantees, within the retention limits:
//! - each logged event reaches a resumable subscription at least once across
//!   reconnects (the client drops duplicates by sequence);
//! - a session receives its LOGGED messages in sequence order;
//! - a cursor older than what the log still holds is reported with ERROR 410
//!   before the replay, so a gap is never silent;
//! - a resumable subscriber that falls behind is disconnected instead of
//!   having logged events dropped, so it reconnects and resumes.
//!
//! Two backends:
//! - [`EventLog::new`]: a ring in this router's memory, for a single router.
//!   It is lost on restart: sequence numbers start from the clock at
//!   startup, so a cursor from before the restart is older than anything
//!   retained and gets a 410.
//! - [`EventLog::shared`] (feature `nats`): a JetStream stream shared by the
//!   pods of a cluster. A pod appends a logged event to the stream instead of
//!   delivering it, and every pod delivers what its consumer reads from the
//!   stream to its own subscribers, so all pods use the stream's order and
//!   numbering, and a client can resume on any pod.

use bytes::Bytes;
use clasp_core::{address::Pattern, codec, LoggedMessage, Message, PublishMessage, SignalType};
use parking_lot::Mutex;
use std::collections::VecDeque;
#[cfg(feature = "nats")]
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::subscription::Subscription;
use crate::SessionId;

/// Which events are logged and how long they are kept.
#[derive(Debug, Clone)]
pub struct ReplayConfig {
    /// Address patterns whose events are logged. Only Events are logged;
    /// Params, Streams, Gestures and Timelines are not.
    pub patterns: Vec<String>,
    /// Most events kept.
    pub max_events: usize,
    /// Most payload bytes kept (encoded LOGGED frames).
    pub max_bytes: usize,
    /// Oldest event kept.
    pub max_age: Duration,
}

impl Default for ReplayConfig {
    fn default() -> Self {
        Self {
            patterns: Vec::new(),
            max_events: 100_000,
            max_bytes: 64 * 1024 * 1024,
            max_age: Duration::from_secs(600),
        }
    }
}

/// Most logged events held for one session while it catches up. A session
/// that collects more is disconnected, and resumes on reconnect.
pub(crate) const MAX_PENDING_DURING_CATCH_UP: usize = 10_000;

/// One logged event.
#[derive(Clone)]
pub(crate) struct LoggedEvent {
    pub seq: u64,
    pub address: Arc<str>,
    pub signal: SignalType,
    /// The session that published it. Like a PUBLISH, it is not sent back
    /// to that session.
    pub author: SessionId,
    /// The encoded LOGGED frame.
    pub frame: Bytes,
    at: Instant,
}

/// Whether an event can go into the log.
///
/// A LOGGED frame is its PUBLISH plus an 8-byte sequence, so a PUBLISH
/// within 8 bytes of the frame limit has no LOGGED form. Such an event is
/// delivered unlogged, like any event on an address that is not logged.
/// Before this check a cluster pod logged it, could not deliver it from the
/// log, and it reached no one. Only a frame near the limit is re-encoded.
pub(crate) fn fits_in_log(publish: &PublishMessage, frame: &[u8]) -> bool {
    let payload = match frame.get(2..4) {
        Some(len) => u16::from_be_bytes([len[0], len[1]]) as usize,
        None => 0,
    };
    if payload + 64 <= clasp_core::frame::MAX_PAYLOAD_SIZE {
        return true;
    }
    codec::encode(&Message::Logged(LoggedMessage {
        seq: u64::MAX,
        publish: publish.clone(),
    }))
    .is_ok()
}

impl LoggedEvent {
    fn new(seq: u64, publish: &PublishMessage, author: &str) -> clasp_core::Result<Self> {
        let frame = codec::encode(&Message::Logged(LoggedMessage {
            seq,
            publish: publish.clone(),
        }))?;
        Ok(Self {
            seq,
            address: Arc::from(publish.address.as_str()),
            signal: publish.signal.unwrap_or(SignalType::Event),
            author: author.to_string(),
            frame,
            at: Instant::now(),
        })
    }

    fn size(&self) -> usize {
        self.frame.len()
    }
}

struct Ring {
    events: VecDeque<LoggedEvent>,
    bytes: usize,
    /// The sequence the next event gets.
    next_seq: u64,
}

/// What a resuming subscription is sent.
pub(crate) struct Replay {
    /// Retained events after the cursor that the subscription matches, in
    /// sequence order.
    pub events: Vec<LoggedEvent>,
    /// The last sequence in the log when it was read.
    pub through: u64,
    /// Some events after the cursor are no longer held.
    pub expired: bool,
}

/// The event log of a router.
pub struct EventLog {
    patterns: Vec<Pattern>,
    backend: Backend,
}

enum Backend {
    Memory(MemoryLog),
    #[cfg(feature = "nats")]
    Shared(SharedLog),
}

fn compile(patterns: &[String]) -> clasp_core::Result<Vec<Pattern>> {
    patterns.iter().map(|p| Pattern::compile(p)).collect()
}

impl EventLog {
    /// A single router's log, in memory, for the events that match
    /// `config.patterns`.
    pub fn new(config: ReplayConfig) -> clasp_core::Result<Self> {
        let patterns = compile(&config.patterns)?;
        // Start from the clock so that a cursor from before a restart is
        // older than anything this log will hold.
        let first = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_micros() as u64)
            .unwrap_or(1)
            .max(1);
        Ok(Self {
            patterns,
            backend: Backend::Memory(MemoryLog {
                config,
                ring: Mutex::new(Ring {
                    events: VecDeque::new(),
                    bytes: 0,
                    next_seq: first,
                }),
            }),
        })
    }

    /// A log shared by the pods of a cluster through a JetStream stream,
    /// for the events that match `patterns`. Retention is the stream's.
    #[cfg(feature = "nats")]
    pub fn shared(
        patterns: &[String],
        log: Arc<clasp_bus::JetStreamLog>,
    ) -> clasp_core::Result<Self> {
        Ok(Self {
            patterns: compile(patterns)?,
            backend: Backend::Shared(SharedLog {
                log,
                live: Mutex::new(None),
                next_id: AtomicU64::new(1),
                instance: uuid::Uuid::new_v4().simple().to_string(),
            }),
        })
    }

    /// Whether the log is shared between routers.
    pub fn is_shared(&self) -> bool {
        !matches!(self.backend, Backend::Memory(_))
    }

    /// Whether a PUBLISH to `address` with this signal type is logged.
    pub fn logs(&self, address: &str, signal: Option<SignalType>) -> bool {
        signal.unwrap_or(SignalType::Event) == SignalType::Event
            && self.patterns.iter().any(|p| p.matches(address))
    }

    /// The sequence of the newest event this router has delivered, or one
    /// below the first sequence it will deliver if there is none yet.
    pub fn last_seq(&self) -> u64 {
        match &self.backend {
            Backend::Memory(memory) => memory.last_seq(),
            #[cfg(feature = "nats")]
            Backend::Shared(shared) => shared.last_seq(),
        }
    }

    pub(crate) fn memory(&self) -> Option<&MemoryLog> {
        match &self.backend {
            Backend::Memory(memory) => Some(memory),
            #[cfg(feature = "nats")]
            Backend::Shared(_) => None,
        }
    }

    #[cfg(feature = "nats")]
    pub(crate) fn as_shared(&self) -> Option<&SharedLog> {
        match &self.backend {
            Backend::Shared(shared) => Some(shared),
            Backend::Memory(_) => None,
        }
    }

    /// The retained events after `cursor` that `subscription` matches, not
    /// counting those `reader` published.
    pub(crate) async fn read_after(
        &self,
        cursor: u64,
        subscription: &Subscription,
        reader: &SessionId,
    ) -> Result<Replay, String> {
        match &self.backend {
            Backend::Memory(memory) => Ok(memory.read_after(cursor, subscription, reader)),
            #[cfg(feature = "nats")]
            Backend::Shared(shared) => shared.read_after(cursor, subscription, reader).await,
        }
    }
}

/// The single-router backend: a bounded ring in memory.
pub(crate) struct MemoryLog {
    config: ReplayConfig,
    ring: Mutex<Ring>,
}

impl MemoryLog {
    fn last_seq(&self) -> u64 {
        self.ring.lock().next_seq - 1
    }

    /// Append an event and hand it to `deliver` while the log is still
    /// locked, so events are delivered in sequence order.
    pub(crate) fn append<R>(
        &self,
        publish: &PublishMessage,
        author: &SessionId,
        deliver: impl FnOnce(&LoggedEvent) -> R,
    ) -> clasp_core::Result<R> {
        let mut ring = self.ring.lock();
        let seq = ring.next_seq;
        let event = LoggedEvent::new(seq, publish, author)?;
        ring.next_seq += 1;
        ring.bytes += event.size();
        ring.events.push_back(event);
        self.evict(&mut ring);
        let event = ring.events.back().expect("just pushed");
        Ok(deliver(event))
    }

    fn evict(&self, ring: &mut Ring) {
        let now = Instant::now();
        while let Some(oldest) = ring.events.front() {
            let too_many = ring.events.len() > self.config.max_events;
            let too_big = ring.bytes > self.config.max_bytes && ring.events.len() > 1;
            let too_old = now.duration_since(oldest.at) > self.config.max_age;
            if !(too_many || too_big || too_old) {
                break;
            }
            let removed = ring.events.pop_front().expect("front exists");
            ring.bytes -= removed.size();
        }
    }

    fn read_after(&self, cursor: u64, subscription: &Subscription, reader: &SessionId) -> Replay {
        let mut ring = self.ring.lock();
        self.evict(&mut ring);
        let through = ring.next_seq - 1;
        // The oldest sequence still held, or the next one when empty.
        let oldest = ring.events.front().map_or(ring.next_seq, |e| e.seq);
        // A cursor from the future means the log was reset under it.
        let expired = cursor > through || (cursor > 0 && cursor + 1 < oldest);
        let after = if cursor > through { 0 } else { cursor };
        let events = ring
            .events
            .iter()
            .filter(|e| e.seq > after)
            .filter(|e| &e.author != reader)
            .filter(|e| subscription.matches(&e.address, Some(e.signal)))
            .cloned()
            .collect();
        Replay {
            events,
            through,
            expired,
        }
    }
}

/// The cluster backend: a JetStream stream every pod appends to and reads.
#[cfg(feature = "nats")]
pub(crate) struct SharedLog {
    log: Arc<clasp_bus::JetStreamLog>,
    /// The sequence of the newest event this router has delivered. Locked
    /// while an event is delivered, so a catch-up that reads it knows every
    /// later event goes through the session's hold. `None` until the router
    /// is first served.
    live: Mutex<Option<u64>>,
    /// Message ids for appends, so the stream drops a retried one.
    next_id: AtomicU64,
    instance: String,
}

#[cfg(feature = "nats")]
impl SharedLog {
    fn last_seq(&self) -> u64 {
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

    /// The stream of appended events after the last one delivered.
    pub(crate) async fn live(
        &self,
    ) -> Result<impl futures::Stream<Item = clasp_bus::BusResult<clasp_bus::LogEntry>>, String>
    {
        self.log
            .live(self.last_seq())
            .await
            .map_err(|e| e.to_string())
    }

    /// Deliver one event read from the stream through `deliver`, under the
    /// live lock. An event at or below the last one delivered (a consumer
    /// that was recreated) is skipped, as is one that does not decode.
    pub(crate) fn deliver<R>(
        &self,
        entry: &clasp_bus::LogEntry,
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

    fn decode(entry: &clasp_bus::LogEntry) -> Option<(PublishMessage, LoggedEvent)> {
        let Ok((Message::Publish(publish), _)) = codec::decode(&entry.payload) else {
            return None;
        };
        let author = entry.author.as_deref().unwrap_or_default();
        let event = LoggedEvent::new(entry.seq, &publish, author).ok()?;
        Some((publish, event))
    }

    async fn read_after(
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

/// Per-session state for resumable subscriptions.
#[derive(Default)]
pub(crate) struct ResumeState {
    /// The session's resumable subscriptions.
    pub subscriptions: Vec<Subscription>,
    /// Set while a resumable subscription is catching up: logged events for
    /// the session wait here so they are sent after the replay, in order.
    pub pending: Option<Vec<LoggedEvent>>,
    /// More events arrived during a catch-up than the session may hold.
    pub overflowed: bool,
}

impl ResumeState {
    /// Whether any resumable subscription wants this event.
    pub fn wants(&self, event: &LoggedEvent) -> bool {
        self.subscriptions
            .iter()
            .any(|s| s.matches(&event.address, Some(event.signal)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clasp_core::{SubscribeOptions, Value};

    /// An event whose PUBLISH frame fits and whose LOGGED frame does not.
    pub(crate) fn event_at_the_limit(address: &str) -> PublishMessage {
        let mut publish = event(address);
        let mut len = clasp_core::frame::MAX_PAYLOAD_SIZE - 64;
        loop {
            publish.value = Some(Value::String("x".repeat(len + 1)));
            if codec::encode(&Message::Publish(publish.clone())).is_err() {
                publish.value = Some(Value::String("x".repeat(len)));
                return publish;
            }
            len += 1;
        }
    }

    #[test]
    fn an_event_at_the_frame_limit_is_not_logged() {
        let small = event("/a");
        let frame = codec::encode(&Message::Publish(small.clone())).unwrap();
        assert!(fits_in_log(&small, &frame));

        let big = event_at_the_limit("/a");
        let frame = codec::encode(&Message::Publish(big.clone())).unwrap();
        assert!(!fits_in_log(&big, &frame), "its LOGGED form is too large");

        let mut under = big.clone();
        under.value = Some(Value::String(
            "x".repeat(clasp_core::frame::MAX_PAYLOAD_SIZE - 200),
        ));
        let frame = codec::encode(&Message::Publish(under.clone())).unwrap();
        assert!(fits_in_log(&under, &frame));
    }

    fn event(address: &str) -> PublishMessage {
        PublishMessage {
            address: address.to_string(),
            signal: Some(SignalType::Event),
            value: Some(Value::Int(1)),
            payload: None,
            samples: None,
            rate: None,
            id: None,
            phase: None,
            timestamp: None,
            timeline: None,
        }
    }

    fn sub(pattern: &str) -> Subscription {
        Subscription::new(
            1,
            "reader".to_string(),
            pattern,
            vec![],
            SubscribeOptions::default(),
        )
        .unwrap()
    }

    fn log(patterns: &[&str]) -> EventLog {
        EventLog::new(ReplayConfig {
            patterns: patterns.iter().map(|p| p.to_string()).collect(),
            ..Default::default()
        })
        .unwrap()
    }

    fn append(log: &EventLog, address: &str, author: &str) -> u64 {
        log.memory()
            .unwrap()
            .append(&event(address), &author.to_string(), |e| e.seq)
            .unwrap()
    }

    #[test]
    fn only_events_on_logged_patterns_are_logged() {
        let log = log(&["/chat/**"]);
        assert!(log.logs("/chat/room/1", Some(SignalType::Event)));
        assert!(log.logs("/chat/room/1", None));
        assert!(!log.logs("/chat/room/1", Some(SignalType::Stream)));
        assert!(!log.logs("/chat/room/1", Some(SignalType::Param)));
        assert!(!log.logs("/lights/1", Some(SignalType::Event)));
    }

    #[test]
    fn sequences_increase_by_one() {
        let log = log(&["/**"]);
        let a = append(&log, "/a", "w");
        let b = append(&log, "/b", "w");
        assert_eq!(b, a + 1);
        assert_eq!(log.last_seq(), b);
    }

    #[test]
    fn the_frame_carries_the_sequence() {
        let log = log(&["/**"]);
        let frame = log
            .memory()
            .unwrap()
            .append(&event("/a"), &"w".to_string(), |e| e.frame.clone())
            .unwrap();
        match codec::decode(&frame).unwrap().0 {
            Message::Logged(logged) => {
                assert_eq!(logged.seq, log.last_seq());
                assert_eq!(logged.publish.address, "/a");
            }
            other => panic!("expected LOGGED, got {other:?}"),
        }
    }

    #[test]
    fn read_after_returns_matching_events_after_the_cursor() {
        let log = log(&["/**"]);
        let first = append(&log, "/chat/a", "w");
        append(&log, "/other", "w");
        let third = append(&log, "/chat/b", "w");
        append(&log, "/chat/c", "reader");

        let replay =
            log.memory()
                .unwrap()
                .read_after(first, &sub("/chat/**"), &"reader".to_string());
        let seqs: Vec<u64> = replay.events.iter().map(|e| e.seq).collect();
        assert_eq!(seqs, vec![third], "after the cursor, matching, not own");
        assert_eq!(replay.through, log.last_seq());
        assert!(!replay.expired);

        let all = log
            .memory()
            .unwrap()
            .read_after(0, &sub("/chat/**"), &"reader".to_string());
        assert_eq!(all.events.len(), 2);
        assert!(!all.expired, "cursor 0 asks for what is retained");
    }

    #[test]
    fn an_evicted_cursor_is_expired() {
        let log = EventLog::new(ReplayConfig {
            patterns: vec!["/**".into()],
            max_events: 2,
            ..Default::default()
        })
        .unwrap();
        let first = append(&log, "/a", "w");
        let second = append(&log, "/a", "w");
        append(&log, "/a", "w");
        append(&log, "/a", "w");
        // Events first and second are gone: a reader at `first` missed `second`.
        let replay = log
            .memory()
            .unwrap()
            .read_after(first, &sub("/**"), &"r".to_string());
        assert!(replay.expired);
        assert_eq!(replay.events.len(), 2);
        // A reader at `second` missed nothing.
        assert!(
            !log.memory()
                .unwrap()
                .read_after(second, &sub("/**"), &"r".to_string())
                .expired
        );
    }

    #[test]
    fn a_cursor_from_before_a_restart_is_expired() {
        let old = log(&["/**"]);
        let cursor = append(&old, "/a", "w");
        std::thread::sleep(Duration::from_millis(2));
        let restarted = log(&["/**"]);
        append(&restarted, "/a", "w");
        let replay = restarted
            .memory()
            .unwrap()
            .read_after(cursor, &sub("/**"), &"r".to_string());
        assert!(replay.expired);
        assert_eq!(replay.events.len(), 1);
    }

    #[test]
    fn a_cursor_from_the_future_is_expired_and_replays_everything() {
        let log = log(&["/**"]);
        append(&log, "/a", "w");
        let replay = log
            .memory()
            .unwrap()
            .read_after(u64::MAX - 1, &sub("/**"), &"r".to_string());
        assert!(replay.expired);
        assert_eq!(replay.events.len(), 1);
    }

    /// A consumer recreated after an error starts after the last event
    /// delivered; if the server hands back one already delivered anyway, it
    /// is skipped rather than sent twice.
    #[cfg(feature = "nats")]
    #[tokio::test]
    #[ignore = "requires a NATS server with JetStream; set TEST_NATS_URL"]
    async fn a_shared_log_skips_an_event_it_already_delivered() {
        let url = std::env::var("TEST_NATS_URL").unwrap_or_else(|_| "nats://localhost:4222".into());
        let tag = format!("{}_dedupe", std::process::id());
        let config = clasp_bus::JetStreamLogConfig {
            stream: format!("CLASP_ROUTER_UNIT_{tag}"),
            subject_root: format!("clasp-log-router-unit-{tag}"),
            memory: true,
            ..Default::default()
        };
        let client = clasp_bus::async_nats::connect(&url).await.unwrap();
        let stream = clasp_bus::JetStreamLog::open(client.clone(), config.clone())
            .await
            .unwrap();
        let log = EventLog::shared(&["/**".to_string()], Arc::new(stream)).unwrap();
        let shared = log.as_shared().unwrap();
        shared.open().await.unwrap();

        let entry = |seq| clasp_bus::LogEntry {
            seq,
            payload: codec::encode(&Message::Publish(event("/a"))).unwrap(),
            author: Some("w".to_string()),
        };
        let base = log.last_seq();
        assert_eq!(
            shared.deliver(&entry(base + 1), |e, _| e.seq),
            Some(base + 1)
        );
        assert_eq!(shared.deliver(&entry(base + 1), |e, _| e.seq), None);
        assert_eq!(
            shared.deliver(&entry(base + 2), |e, _| e.seq),
            Some(base + 2)
        );
        assert_eq!(log.last_seq(), base + 2);

        let _ = clasp_bus::async_nats::jetstream::new(client)
            .delete_stream(&config.stream)
            .await;
    }

    #[test]
    fn age_and_size_limits_evict() {
        let log = EventLog::new(ReplayConfig {
            patterns: vec!["/**".into()],
            max_age: Duration::from_millis(20),
            ..Default::default()
        })
        .unwrap();
        append(&log, "/a", "w");
        std::thread::sleep(Duration::from_millis(40));
        assert!(log
            .memory()
            .unwrap()
            .read_after(0, &sub("/**"), &"r".to_string())
            .events
            .is_empty());

        let log = EventLog::new(ReplayConfig {
            patterns: vec!["/**".into()],
            max_bytes: 1,
            ..Default::default()
        })
        .unwrap();
        append(&log, "/a", "w");
        append(&log, "/a", "w");
        assert_eq!(
            log.memory()
                .unwrap()
                .read_after(0, &sub("/**"), &"r".to_string())
                .events
                .len(),
            1,
            "the newest event is kept even when it alone is over the limit"
        );
    }
}
