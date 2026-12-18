//! NATS-backed cross-pod signal bus (feature `nats`).
//!
//! Implements [`SignalBus`] over NATS core (at-most-once, interest-only
//! delivery, the right fit for ephemeral real-time fanout). Each published
//! signal is wrapped in an envelope tagged with the originating pod id:
//! a pod is subscribed to the same subjects it publishes to, so NATS echoes
//! its own signals back, and the inbound path drops envelopes whose origin is
//! this pod (local fanout already delivered them). This is the subject-interest
//! model: a publish goes to one subject, NATS delivers to every pod with
//! interest, and each pod re-runs its local subscription trie to deliver
//! precisely. rmp-serde (msgpack) is used on the wire, matching the CLASP codec.
//!
//! NATS delivers a message once per matching subscription, and a pod's
//! subjects can overlap (`clasp.a.>` and `clasp.a.b`). Each envelope therefore
//! also carries a sequence number that increases per bus instance, and the
//! reader tasks of a bus share one [`SignalDeduper`] so a signal that arrives
//! on several subscriptions is forwarded to the router once.

use std::collections::HashMap;
use std::ops::ControlFlow;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use async_trait::async_trait;
use bytes::Bytes;
use futures::StreamExt;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::bus::{BusError, BusHealth, BusResult, InboundSignal, SignalBus};
use crate::dedup::SignalDeduper;

/// Default inbound channel capacity. Bounded so a slow local fanout applies
/// backpressure to the reader task (and in turn lets NATS surface this pod as a
/// slow consumer) rather than growing unbounded.
const DEFAULT_INBOUND_CAPACITY: usize = 1024;

/// Messages each NATS subscription buffers for a pod that is behind (the
/// client's default is 65,536). Past this the server's messages are dropped
/// and counted as slow-consumer events, so a stalled pod holds at most this
/// many per subject instead of a backlog that takes minutes to drain.
const SUBSCRIPTION_CAPACITY: usize = 4096;

/// Commands the NATS client buffers between the bus and its connection (the
/// client's default is 2048). While the client reconnects it takes no more,
/// and once it is back it sends what it buffered, however old. The bus
/// holds publishes itself while the client does not take them (see
/// `nats/held.rs`), so this bounds how many go out late.
const CLIENT_CAPACITY: usize = 256;

/// Loop-prevention and dedup envelope: wraps each signal with its originating
/// pod id and that pod's publish sequence number.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct BusEnvelope {
    /// Originating pod id.
    origin: String,
    /// The encoded CLASP message (a `Publish`).
    payload: Vec<u8>,
    /// Publish sequence number, increasing per bus instance from 1. Together
    /// with `origin` it identifies one published signal, which is what lets a
    /// receiver recognise the copies NATS delivers to overlapping
    /// subscriptions. It is the last field and optional so a two-field
    /// envelope written before it existed still decodes; such a signal is
    /// forwarded without dedup. The tolerance is one way only: the envelope is
    /// a positional msgpack array, and a decoder built for two fields rejects
    /// an array of three, so a pod that predates this field drops signals from
    /// a pod that has it.
    #[serde(default)]
    seq: Option<u64>,
}

impl BusEnvelope {
    /// Owned-encode, used only by tests for roundtrip checks; the publish path
    /// uses the borrowing [`BusEnvelopeRef`].
    #[cfg(test)]
    fn encode(&self) -> Result<Vec<u8>, rmp_serde::encode::Error> {
        rmp_serde::to_vec(self)
    }

    fn decode(bytes: &[u8]) -> Result<Self, rmp_serde::decode::Error> {
        rmp_serde::from_slice(bytes)
    }
}

/// Borrowing form of [`BusEnvelope`] for the publish hot path: serializes the
/// already-encoded payload by reference, so wrapping it adds no copy of the
/// message bytes (only the msgpack framing). Field order matches `BusEnvelope`,
/// so it decodes back into one.
#[derive(Serialize)]
struct BusEnvelopeRef<'a> {
    origin: &'a str,
    payload: &'a [u8],
    seq: u64,
}

/// An inbound envelope that passed loop prevention: a signal from another
/// pod, not yet checked for being a duplicate.
struct Foreign {
    signal: InboundSignal,
    /// The publisher's sequence number, absent on an envelope from a pod that
    /// predates sequence stamping.
    seq: Option<u64>,
}

/// Decode a raw inbound NATS payload and apply loop prevention: returns `None`
/// for this pod's own echoed signals and for malformed payloads.
fn foreign_from(subject: String, payload: &[u8], my_origin: &str) -> Option<Foreign> {
    let envelope = BusEnvelope::decode(payload).ok()?;
    if envelope.origin == my_origin {
        return None;
    }
    Some(Foreign {
        seq: envelope.seq,
        signal: InboundSignal {
            subject,
            origin: envelope.origin,
            payload: envelope.payload,
        },
    })
}

/// Handle one message read from a subscription: loop prevention, duplicate
/// suppression, then hand-off to the router's inbound channel. This is the
/// whole body of a reader task's loop, kept as a function so tests drive the
/// same code the readers run.
///
/// Returns `Break` when the router has dropped the receiver, which means the
/// bus is shutting down and the reader should stop.
async fn forward(
    subject: String,
    payload: &[u8],
    my_origin: &str,
    dedup: &Mutex<SignalDeduper>,
    inbound_tx: &mpsc::Sender<InboundSignal>,
) -> ControlFlow<()> {
    let Some(foreign) = foreign_from(subject, payload, my_origin) else {
        return ControlFlow::Continue(());
    };
    // Take a channel slot BEFORE consulting the deduper. The bounded wait
    // applies backpressure; an error means the router dropped the receiver.
    //
    // The order matters. Once this reader marks the signal as seen, every
    // other reader drops its copy, so this reader must be certain to deliver.
    // With the slot already held there is no await after the mark, and a
    // reader aborted by `unsubscribe` (aborts land only at an await) cannot
    // take a marked but undelivered signal down with it while another
    // subscription still wanted that signal.
    let Ok(slot) = inbound_tx.reserve().await else {
        return ControlFlow::Break(());
    };
    // Mark and enqueue under one lock. Readers run in parallel on a
    // multi-thread runtime; if the lock were released between the two, a
    // reader could mark seq k and be preempted, and another reader would
    // skip k as a duplicate and enqueue k+1 ahead of it, reordering one
    // publisher's signals. `Permit::send` is synchronous and never blocks,
    // so the lock is still not held across an await.
    let mut seen = dedup
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    // A signal without a sequence number cannot be told apart from its
    // copies and is always forwarded.
    let first_copy = match foreign.seq {
        Some(seq) => seen.first_sighting(&foreign.signal.origin, seq),
        None => true,
    };
    if first_copy {
        slot.send(foreign.signal);
    }
    drop(seen);
    ControlFlow::Continue(())
}

/// Minimum time between two slow-consumer warnings. A slow consumer produces
/// one event per dropped message, so an unthrottled log would flood exactly
/// when the pod is already overloaded.
const SLOW_CONSUMER_LOG_INTERVAL_MS: u64 = 5_000;

/// Connection-event bookkeeping shared between the bus and the callback the
/// NATS client runs for each connection event.
struct ConnectionEvents {
    /// Slow-consumer events seen since connect.
    slow_consumer: AtomicU64,
    /// When the last slow-consumer warning was logged, in milliseconds since
    /// `started` plus one, so that zero means never.
    last_slow_log_ms: AtomicU64,
    /// The slow-consumer count at the last warning, to report how many events
    /// each warning stands for.
    slow_at_last_log: AtomicU64,
    started: Instant,
}

impl ConnectionEvents {
    fn new() -> Self {
        Self {
            slow_consumer: AtomicU64::new(0),
            last_slow_log_ms: AtomicU64::new(0),
            slow_at_last_log: AtomicU64::new(0),
            started: Instant::now(),
        }
    }

    /// Count one slow-consumer event. Returns `Some((total, since_last))` when
    /// a warning is due: on the first event, and afterwards at most once per
    /// [`SLOW_CONSUMER_LOG_INTERVAL_MS`]. `now_ms` is the time since `started`.
    fn record_slow_consumer(&self, now_ms: u64) -> Option<(u64, u64)> {
        let total = self.slow_consumer.fetch_add(1, Ordering::Relaxed) + 1;
        let stamp = now_ms + 1;
        let last = self.last_slow_log_ms.load(Ordering::Relaxed);
        let due = last == 0 || stamp.saturating_sub(last) >= SLOW_CONSUMER_LOG_INTERVAL_MS;
        if !due {
            return None;
        }
        // Only one of several racing callers logs.
        self.last_slow_log_ms
            .compare_exchange(last, stamp, Ordering::Relaxed, Ordering::Relaxed)
            .ok()?;
        let previous = self.slow_at_last_log.swap(total, Ordering::Relaxed);
        Some((total, total.saturating_sub(previous)))
    }

    /// Handle one connection event from the NATS client: count and log.
    fn on_event(&self, origin: &str, event: async_nats::Event) {
        use async_nats::Event;
        match event {
            Event::SlowConsumer(sid) => {
                let now_ms = self.started.elapsed().as_millis() as u64;
                if let Some((total, since_last)) = self.record_slow_consumer(now_ms) {
                    tracing::warn!(
                        pod = %origin,
                        subscription = sid,
                        total,
                        since_last,
                        "NATS slow consumer: this pod is not draining cross-pod signals fast \
                         enough and the client is dropping them"
                    );
                }
            }
            Event::Disconnected => {
                tracing::warn!(
                    pod = %origin,
                    "NATS disconnected; cross-pod signals are not delivered until it reconnects"
                );
            }
            Event::Connected => tracing::info!(pod = %origin, "NATS connected"),
            Event::LameDuckMode => {
                tracing::warn!(pod = %origin, "NATS server entered lame duck mode")
            }
            Event::ServerError(err) => {
                tracing::warn!(pod = %origin, "NATS server error: {err}")
            }
            Event::ClientError(err) => {
                tracing::warn!(pod = %origin, "NATS client error: {err}")
            }
            Event::Draining => tracing::info!(pod = %origin, "NATS connection draining"),
            Event::Closed => tracing::info!(pod = %origin, "NATS connection closed"),
        }
    }
}

/// NATS-backed signal bus. Created with [`NatsSignalBus::connect`], which also
/// returns the inbound receiver the router drains to fan received signals out
/// to local subscribers.
pub struct NatsSignalBus {
    client: async_nats::Client,
    origin: String,
    inbound_tx: mpsc::Sender<InboundSignal>,
    /// Next publish sequence number, stamped on every envelope.
    next_seq: AtomicU64,
    /// Recently forwarded `(origin, seq)` pairs, shared by every reader task
    /// so a signal matching several subscriptions is forwarded once.
    dedup: Arc<Mutex<SignalDeduper>>,
    /// Connection-event counters, shared with the client's event callback.
    events: Arc<ConnectionEvents>,
    /// Per-subject reader task handles, aborted on `unsubscribe`/drop to release
    /// the underlying NATS subscription.
    subs: Mutex<HashMap<String, JoinHandle<()>>>,
    /// The queue publishes wait in for the client, so a slow server never
    /// holds up the caller.
    publisher: Publisher,
}

impl NatsSignalBus {
    /// Connect to NATS at `url` with default client options, tagging
    /// published signals with `origin` for loop prevention. Returns the bus
    /// and the inbound receiver.
    ///
    /// `origin` is this pod's id. It must equal the pod id of the router the
    /// bus is given to, and it must be unique per process start: peers key
    /// duplicate suppression on it, and the sequence numbers a bus stamps
    /// restart with the process.
    ///
    /// This connects without authentication or TLS. Use
    /// [`connect_with_options`](Self::connect_with_options) to supply them.
    pub async fn connect(
        url: &str,
        origin: impl Into<String>,
    ) -> BusResult<(Self, mpsc::Receiver<InboundSignal>)> {
        Self::connect_with_capacity(url, origin, DEFAULT_INBOUND_CAPACITY).await
    }

    /// Like [`connect`](Self::connect) with an explicit inbound channel
    /// capacity.
    pub async fn connect_with_capacity(
        url: &str,
        origin: impl Into<String>,
        inbound_capacity: usize,
    ) -> BusResult<(Self, mpsc::Receiver<InboundSignal>)> {
        Self::connect_with_options(
            url,
            origin,
            async_nats::ConnectOptions::new().ping_interval(Self::PING_INTERVAL),
            inbound_capacity,
        )
        .await
    }

    /// Connect with caller-supplied NATS client options.
    ///
    /// This is how a deployment secures the pod-to-bus link: build an
    /// `async_nats::ConnectOptions` (re-exported as `clasp_bus::async_nats`)
    /// with the credentials and TLS settings the server requires, for example
    /// `user_and_password`, `token`, `nkey`, `credentials_file`,
    /// `require_tls`, `add_root_certificates`, and `name`, and pass it here.
    /// Set `ping_interval` to [`PING_INTERVAL`](Self::PING_INTERVAL), as
    /// `connect` does, or a silent connection takes minutes to notice.
    /// [`DEFAULT_INBOUND_CAPACITY`](Self::DEFAULT_INBOUND_CAPACITY) is the
    /// capacity `connect` uses.
    ///
    /// `url` may list several servers separated by commas; the client
    /// connects to one of them and fails over to the others. The bus turns
    /// on `no_echo`: a pod never needs its own publishes back, and it drops
    /// them by origin anyway.
    ///
    /// Each NATS subscription buffers at most 4096 messages for a pod that
    /// is behind (the client's default is 65,536); a capacity set on the
    /// options passed in is replaced.
    ///
    /// The bus installs its own `event_callback` on the options, to count
    /// slow-consumer events (see
    /// [`slow_consumer_events`](Self::slow_consumer_events)) and to log
    /// slow consumers, disconnects and reconnects. The client holds a single
    /// callback and does not expose one already set, so an `event_callback`
    /// on the options passed in is replaced, not composed with.
    pub async fn connect_with_options(
        url: &str,
        origin: impl Into<String>,
        options: async_nats::ConnectOptions,
        inbound_capacity: usize,
    ) -> BusResult<(Self, mpsc::Receiver<InboundSignal>)> {
        let origin = origin.into();
        let events = Arc::new(ConnectionEvents::new());
        let options = {
            let events = Arc::clone(&events);
            let origin = origin.clone();
            options
                .no_echo()
                .subscription_capacity(SUBSCRIPTION_CAPACITY)
                .client_capacity(CLIENT_CAPACITY)
                .event_callback(move |event| {
                    // Counting and logging are synchronous, so do them before the
                    // returned future rather than inside it.
                    events.on_event(&origin, event);
                    async {}
                })
        };
        let servers: Vec<&str> = url.split(',').map(str::trim).collect();
        let client = options
            .connect(servers)
            .await
            .map_err(|e| BusError::Connection(e.to_string()))?;
        let (inbound_tx, inbound_rx) = mpsc::channel(inbound_capacity.max(1));
        let publisher = Publisher::spawn(client.clone(), origin.clone(), PUBLISH_QUEUE_BYTES);
        let bus = Self {
            publisher,
            client,
            origin,
            inbound_tx,
            next_seq: AtomicU64::new(1),
            dedup: Arc::new(Mutex::new(SignalDeduper::new())),
            events,
            subs: Mutex::new(HashMap::new()),
        };
        Ok((bus, inbound_rx))
    }

    /// The inbound channel capacity [`connect`](Self::connect) uses.
    pub const DEFAULT_INBOUND_CAPACITY: usize = DEFAULT_INBOUND_CAPACITY;

    /// How often [`connect`](Self::connect) has the client ping the server;
    /// set it on options passed to
    /// [`connect_with_options`](Self::connect_with_options) too. With two
    /// pings unanswered the client drops the connection and reconnects, so
    /// a connection that went silent (packets dropped, not refused) is found
    /// in 10 to 15 s. The client's default of 60 s took nearly two minutes,
    /// and until then the pod took the bus for up and missed every cross-pod
    /// signal.
    pub const PING_INTERVAL: std::time::Duration = std::time::Duration::from_secs(5);

    /// The NATS connection this bus uses, for other NATS work on the same
    /// connection (the JetStream event log).
    pub fn client(&self) -> async_nats::Client {
        self.client.clone()
    }

    /// Number of slow-consumer events the NATS client has reported on this
    /// connection since it was made.
    ///
    /// The client reports one each time it has to drop a message for a
    /// subscription whose buffer is full, which happens when this pod's
    /// inbound channel stays full because the router is not draining it. A
    /// rising value means cross-pod signals are being lost on this pod. It is
    /// a lower bound: the client's own event queue is bounded and sheds events
    /// under heavy pressure.
    pub fn slow_consumer_events(&self) -> u64 {
        self.events.slow_consumer.load(Ordering::Relaxed)
    }

    /// Publishes dropped since connect because more than 8 MiB of them were
    /// waiting for the NATS client (a slow or unreachable server). A
    /// publish never waits; past that it is dropped.
    pub fn dropped_publishes(&self) -> u64 {
        self.publisher.dropped()
    }

    /// Publishes held while the NATS client was not taking them (the server
    /// away or slow) and then dropped as stale: a SET replaced by a later
    /// SET to the same address, a stream sample or a gesture's start or
    /// move, an event or other publish older than the max event age.
    pub fn stale_publishes(&self) -> u64 {
        self.publisher.discarded()
    }

    /// How long an event, or any publish other than a SET or a stream or
    /// gesture sample, may wait while the NATS client is not taking
    /// publishes; older ones are dropped. 5 seconds unless set; at least 1
    /// second (a shorter age is taken as 1 s), since a publish waits in the
    /// queue a moment even with the server up.
    pub fn set_max_event_age(&self, age: std::time::Duration) {
        self.publisher
            .set_max_event_age(age.max(std::time::Duration::from_secs(1)));
    }

    /// The max event age a bus starts with.
    pub const DEFAULT_MAX_EVENT_AGE: std::time::Duration = publisher::DEFAULT_MAX_EVENT_AGE;
}

#[async_trait]
impl SignalBus for NatsSignalBus {
    async fn publish(&self, subject: &str, payload: Bytes) -> BusResult<()> {
        // Wrap by reference so the already-encoded payload is not copied; only
        // the msgpack framing is allocated.
        let envelope = BusEnvelopeRef {
            origin: &self.origin,
            payload: &payload,
            seq: self.next_seq.fetch_add(1, Ordering::Relaxed),
        };
        let bytes = rmp_serde::to_vec(&envelope).map_err(|e| BusError::Publish(e.to_string()))?;
        let kind = Kind::of(&payload);
        if self
            .publisher
            .push(&self.origin, subject.to_string(), Bytes::from(bytes), kind)
        {
            Ok(())
        } else {
            Err(BusError::Publish("publish queue full".to_string()))
        }
    }

    async fn subscribe(&self, subject: &str) -> BusResult<()> {
        // Idempotent: the caller refcounts overlapping subjects, but guard
        // duplicates so a repeat does not leak a second reader task.
        if self.subs.lock().unwrap().contains_key(subject) {
            return Ok(());
        }

        let mut subscriber = self
            .client
            .subscribe(subject.to_string())
            .await
            .map_err(|e| BusError::Subscribe(e.to_string()))?;

        let inbound_tx = self.inbound_tx.clone();
        let origin = self.origin.clone();
        let dedup = Arc::clone(&self.dedup);
        let handle = tokio::spawn(async move {
            while let Some(msg) = subscriber.next().await {
                let step = forward(
                    msg.subject.to_string(),
                    &msg.payload,
                    &origin,
                    &dedup,
                    &inbound_tx,
                )
                .await;
                if step.is_break() {
                    break;
                }
            }
        });

        // Re-check for a concurrent insert before storing.
        let mut subs = self.subs.lock().unwrap();
        if subs.contains_key(subject) {
            handle.abort();
        } else {
            subs.insert(subject.to_string(), handle);
        }
        Ok(())
    }

    async fn unsubscribe(&self, subject: &str) -> BusResult<()> {
        let handle = self.subs.lock().unwrap().remove(subject);
        if let Some(handle) = handle {
            handle.abort();
        }
        Ok(())
    }

    fn is_local(&self) -> bool {
        false
    }

    fn reconnects(&self) -> u64 {
        // Every connect after the first is a reconnect. Counted from the
        // client's own statistics, not from its events: those pass through
        // a bounded queue that sheds them under pressure (a slow-consumer
        // flood), and a lost Connected would mean no resync.
        self.client
            .statistics()
            .connects
            .load(Ordering::Relaxed)
            .saturating_sub(1)
    }

    fn health(&self) -> BusHealth {
        BusHealth {
            connected: self.client.connection_state() == async_nats::connection::State::Connected,
            reconnects: self.reconnects(),
            slow_consumer_events: self.slow_consumer_events(),
            dropped_publishes: self.dropped_publishes(),
            stale_publishes: self.stale_publishes(),
        }
    }
}

impl Drop for NatsSignalBus {
    fn drop(&mut self) {
        // Abort reader tasks so they drop their NATS subscriptions.
        for (_, handle) in self.subs.lock().unwrap().drain() {
            handle.abort();
        }
    }
}

mod held;
mod publisher;
use held::Kind;
use publisher::{Publisher, PUBLISH_QUEUE_BYTES};

#[cfg(test)]
mod test_server;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod outage_tests;

#[cfg(test)]
mod health_tests;
