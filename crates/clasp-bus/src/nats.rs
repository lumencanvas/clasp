//! NATS-backed cross-pod signal bus (feature `nats`).
//!
//! Implements [`SignalBus`] over NATS core (at-most-once, interest-only
//! delivery, the right fit for ephemeral real-time fanout). Each published
//! signal is wrapped in a [`BusEnvelope`] tagged with the originating pod id:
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

use crate::bus::{BusError, BusResult, InboundSignal, SignalBus};
use crate::dedup::SignalDeduper;

/// Default inbound channel capacity. Bounded so a slow local fanout applies
/// backpressure to the reader task (and in turn lets NATS surface this pod as a
/// slow consumer) rather than growing unbounded.
const DEFAULT_INBOUND_CAPACITY: usize = 1024;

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
            async_nats::ConnectOptions::new(),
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
    /// [`DEFAULT_INBOUND_CAPACITY`](Self::DEFAULT_INBOUND_CAPACITY) is the
    /// capacity `connect` uses.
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
            options.event_callback(move |event| {
                // Counting and logging are synchronous, so do them before the
                // returned future rather than inside it.
                events.on_event(&origin, event);
                async {}
            })
        };
        let client = options
            .connect(url)
            .await
            .map_err(|e| BusError::Connection(e.to_string()))?;
        let (inbound_tx, inbound_rx) = mpsc::channel(inbound_capacity.max(1));
        let bus = Self {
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
        self.client
            .publish(subject.to_string(), Bytes::from(bytes))
            .await
            .map_err(|e| BusError::Publish(e.to_string()))?;
        Ok(())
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
}

impl Drop for NatsSignalBus {
    fn drop(&mut self) {
        // Abort reader tasks so they drop their NATS subscriptions.
        for (_, handle) in self.subs.lock().unwrap().drain() {
            handle.abort();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn envelope_roundtrips() {
        let env = BusEnvelope {
            origin: "pod-a".into(),
            payload: vec![1, 2, 3, 0xff, 0x00],
            seq: Some(9),
        };
        let bytes = env.encode().unwrap();
        let back = BusEnvelope::decode(&bytes).unwrap();
        assert_eq!(back.origin, "pod-a");
        assert_eq!(back.payload, vec![1, 2, 3, 0xff, 0x00]);
        assert_eq!(back.seq, Some(9));
    }

    fn dedup() -> Mutex<SignalDeduper> {
        Mutex::new(SignalDeduper::new())
    }

    /// Run one payload through [`forward`], the function the reader tasks
    /// run, and return what it handed to the router, if anything.
    fn inbound_from(
        subject: String,
        payload: &[u8],
        my_origin: &str,
        dedup: &Mutex<SignalDeduper>,
    ) -> Option<InboundSignal> {
        let (tx, mut rx) = mpsc::channel(1);
        let step = block_on(forward(subject, payload, my_origin, dedup, &tx));
        assert!(step.is_continue(), "the receiver is still open");
        rx.try_recv().ok()
    }

    fn block_on<F: std::future::Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(future)
    }

    fn envelope(origin: &str, seq: u64, payload: &[u8]) -> Vec<u8> {
        rmp_serde::to_vec(&BusEnvelopeRef {
            origin,
            payload,
            seq,
        })
        .unwrap()
    }

    /// What the publish path writes decodes into the owned envelope.
    #[test]
    fn publish_form_decodes_with_its_sequence() {
        let back = BusEnvelope::decode(&envelope("pod-a", 41, b"sig")).unwrap();
        assert_eq!(back.origin, "pod-a");
        assert_eq!(back.payload, b"sig".to_vec());
        assert_eq!(back.seq, Some(41));
    }

    /// The envelope as written before the sequence number existed.
    #[derive(Serialize, Deserialize)]
    struct LegacyEnvelope {
        origin: String,
        payload: Vec<u8>,
    }

    /// A two-field envelope still decodes, with no sequence, and is forwarded
    /// every time because it cannot be deduplicated.
    #[test]
    fn envelope_without_sequence_still_decodes_and_is_never_deduplicated() {
        let bytes = rmp_serde::to_vec(&LegacyEnvelope {
            origin: "old-pod".into(),
            payload: b"sig".to_vec(),
        })
        .unwrap();
        let back = BusEnvelope::decode(&bytes).unwrap();
        assert_eq!(back.origin, "old-pod");
        assert_eq!(back.seq, None);

        let d = dedup();
        assert!(inbound_from("clasp.a".into(), &bytes, "me", &d).is_some());
        assert!(inbound_from("clasp.a".into(), &bytes, "me", &d).is_some());
    }

    /// The same envelope arriving on two subscriptions is forwarded once.
    #[test]
    fn inbound_drops_second_copy_of_one_signal() {
        let d = dedup();
        let bytes = envelope("other", 1, b"sig");
        assert!(inbound_from("clasp.a.b".into(), &bytes, "me", &d).is_some());
        assert!(
            inbound_from("clasp.a.b".into(), &bytes, "me", &d).is_none(),
            "the copy from the second matching subscription must be dropped"
        );
        // The next signal from the same pod is distinct, even with the same
        // payload.
        let next = envelope("other", 2, b"sig");
        assert!(inbound_from("clasp.a.b".into(), &next, "me", &d).is_some());
        // The same sequence from another pod is distinct too.
        let third = envelope("third", 1, b"sig");
        assert!(inbound_from("clasp.a.b".into(), &third, "me", &d).is_some());
    }

    /// Own echoes are dropped before the deduper and never occupy it.
    #[test]
    fn own_echo_does_not_reach_the_deduper() {
        let d = dedup();
        let bytes = envelope("me", 1, b"sig");
        assert!(inbound_from("clasp.a".into(), &bytes, "me", &d).is_none());
        assert_eq!(d.lock().unwrap().tracked_origins(), 0);
    }

    #[test]
    fn decode_rejects_truncated() {
        let env = BusEnvelope {
            origin: "x".into(),
            payload: vec![1, 2, 3, 4, 5],
            seq: Some(1),
        };
        let mut bytes = env.encode().unwrap();
        bytes.truncate(bytes.len() / 2);
        assert!(BusEnvelope::decode(&bytes).is_err());
    }

    #[test]
    fn inbound_drops_own_origin() {
        // Loop prevention: a pod must not re-deliver its own echoed signals.
        let env = BusEnvelope {
            origin: "me".into(),
            payload: b"sig".to_vec(),
            seq: Some(1),
        };
        let bytes = env.encode().unwrap();
        assert!(inbound_from("clasp.a".into(), &bytes, "me", &dedup()).is_none());
    }

    #[test]
    fn inbound_passes_foreign_origin() {
        let env = BusEnvelope {
            origin: "other".into(),
            payload: b"sig".to_vec(),
            seq: Some(1),
        };
        let bytes = env.encode().unwrap();
        let got =
            inbound_from("clasp.a".into(), &bytes, "me", &dedup()).expect("deliver foreign signal");
        assert_eq!(got.subject, "clasp.a");
        assert_eq!(got.origin, "other", "the publisher's pod id is carried");
        assert_eq!(got.payload, b"sig".to_vec());
    }

    #[test]
    fn inbound_drops_malformed() {
        assert!(inbound_from("clasp.a".into(), b"\xff\xff not msgpack", "me", &dedup()).is_none());
    }

    /// Two readers, as two overlapping subscriptions would have, each handed
    /// a copy of the same signals and feeding one inbound channel: the router
    /// gets each signal once.
    #[tokio::test]
    async fn two_readers_forward_each_signal_once() {
        let d = dedup();
        let (tx, mut rx) = mpsc::channel(16);
        for seq in 1..=3u64 {
            let bytes = envelope("other", seq, &[seq as u8]);
            // The wildcard subscription's reader and the literal one's.
            for _reader in 0..2 {
                let step = forward("clasp.a.b".into(), &bytes, "me", &d, &tx).await;
                assert!(step.is_continue());
            }
        }
        let mut got = Vec::new();
        while let Ok(signal) = rx.try_recv() {
            got.push(signal.payload);
        }
        assert_eq!(got, vec![vec![1], vec![2], vec![3]]);
    }

    /// Once the router has dropped the receiver the reader is told to stop.
    #[tokio::test]
    async fn forward_breaks_when_the_receiver_is_gone() {
        let d = dedup();
        let (tx, rx) = mpsc::channel(1);
        drop(rx);
        let bytes = envelope("other", 1, b"sig");
        let step = forward("clasp.a".into(), &bytes, "me", &d, &tx).await;
        assert!(step.is_break());
    }

    /// A reader takes its channel slot before it marks a signal as seen. A
    /// reader that is aborted (by `unsubscribe`) while waiting for a slot has
    /// therefore not marked anything, and the other subscription's reader
    /// still forwards its copy of the same signal.
    #[tokio::test]
    async fn aborted_reader_does_not_swallow_a_signal_another_reader_wants() {
        let d = Arc::new(dedup());
        let (tx, mut rx) = mpsc::channel(1);

        // Fill the channel so the next reader has to wait for a slot.
        let filler = envelope("other", 1, b"filler");
        assert!(forward("clasp.a.b".into(), &filler, "me", &d, &tx)
            .await
            .is_continue());

        let wanted = envelope("other", 2, b"wanted");
        let first = {
            let (d, tx, wanted) = (Arc::clone(&d), tx.clone(), wanted.clone());
            tokio::spawn(async move { forward("clasp.a.b".into(), &wanted, "me", &d, &tx).await })
        };
        // Let the first reader run up to its wait for a slot, then abort it
        // as `unsubscribe` would.
        for _ in 0..10 {
            tokio::task::yield_now().await;
        }
        assert!(
            !first.is_finished(),
            "the reader should be waiting for a slot"
        );
        first.abort();
        assert!(first.await.unwrap_err().is_cancelled());

        // A slot frees, and the second subscription's reader gets its copy.
        assert_eq!(rx.recv().await.unwrap().payload, b"filler".to_vec());
        assert!(forward("clasp.a.b".into(), &wanted, "me", &d, &tx)
            .await
            .is_continue());
        let got = rx
            .try_recv()
            .expect("the surviving reader must forward the signal");
        assert_eq!(got.payload, b"wanted".to_vec());
    }

    /// Readers on separate threads, as the reader tasks of overlapping
    /// subscriptions are on a multi-thread runtime, each walk the same
    /// in-order stream from one publisher. The router must receive the
    /// signals in publish order. That holds only if marking a signal as seen
    /// and putting it in the channel are one step: if a reader could mark
    /// seq k and be preempted before sending it, the other reader would skip
    /// k as a duplicate and send k+1 ahead of it.
    ///
    /// The race needs a preemption at one exact point, so this is a stress
    /// test with more reader threads than a machine has cores to force
    /// preemptions. It cannot fail on correct code, and on the split
    /// mark-then-send it failed within three rounds on every run tried.
    #[test]
    fn concurrent_readers_keep_one_publishers_signals_in_order() {
        const SIGNALS: u64 = 50_000;
        const ROUNDS: usize = 3;
        const READERS: usize = 16;

        let envelopes: Arc<Vec<Vec<u8>>> = Arc::new(
            (1..=SIGNALS)
                .map(|seq| envelope("other", seq, &seq.to_le_bytes()))
                .collect(),
        );

        for round in 0..ROUNDS {
            // A window that holds every id, so a late copy is never
            // forwarded again and mistaken for a reordering.
            let d = Arc::new(Mutex::new(SignalDeduper::with_limits(
                SIGNALS as usize + 1,
                4,
            )));
            let (tx, mut rx) = mpsc::channel(DEFAULT_INBOUND_CAPACITY);
            let readers: Vec<_> = (0..READERS)
                .map(|_| {
                    let (envelopes, d, tx) = (Arc::clone(&envelopes), Arc::clone(&d), tx.clone());
                    std::thread::spawn(move || {
                        block_on(async {
                            for bytes in envelopes.iter() {
                                let step = forward("clasp.a.b".into(), bytes, "me", &d, &tx).await;
                                assert!(step.is_continue());
                            }
                        })
                    })
                })
                .collect();
            drop(tx);

            let mut last = 0u64;
            let mut received = 0u64;
            while let Some(signal) = rx.blocking_recv() {
                let seq = u64::from_le_bytes(signal.payload.as_slice().try_into().unwrap());
                assert!(
                    seq > last,
                    "round {round}: seq {seq} was delivered after seq {last}"
                );
                last = seq;
                received += 1;
            }
            for reader in readers {
                reader.join().unwrap();
            }
            assert_eq!(
                received, SIGNALS,
                "round {round}: every signal arrives once"
            );
        }
    }

    #[test]
    fn slow_consumer_events_are_counted_and_warnings_throttled() {
        let events = ConnectionEvents::new();
        // The first event of a streak warns at once.
        assert_eq!(events.record_slow_consumer(0), Some((1, 1)));
        // A burst within the interval is counted but not logged.
        for i in 0..99 {
            assert_eq!(events.record_slow_consumer(1 + i), None);
        }
        assert_eq!(events.slow_consumer.load(Ordering::Relaxed), 100);
        assert_eq!(
            events.record_slow_consumer(SLOW_CONSUMER_LOG_INTERVAL_MS - 1),
            None
        );
        // Once the interval has passed the next event warns again and reports
        // how many events the warning stands for.
        assert_eq!(
            events.record_slow_consumer(SLOW_CONSUMER_LOG_INTERVAL_MS),
            Some((102, 101))
        );
        assert_eq!(
            events.record_slow_consumer(SLOW_CONSUMER_LOG_INTERVAL_MS + 1),
            None
        );
        assert_eq!(
            events.record_slow_consumer(3 * SLOW_CONSUMER_LOG_INTERVAL_MS),
            Some((104, 2))
        );
    }

    #[test]
    fn connection_events_are_handled_without_panicking() {
        let events = ConnectionEvents::new();
        events.on_event("pod-a", async_nats::Event::Connected);
        events.on_event("pod-a", async_nats::Event::Disconnected);
        events.on_event("pod-a", async_nats::Event::LameDuckMode);
        events.on_event("pod-a", async_nats::Event::Draining);
        events.on_event("pod-a", async_nats::Event::Closed);
        assert_eq!(events.slow_consumer.load(Ordering::Relaxed), 0);
        events.on_event("pod-a", async_nats::Event::SlowConsumer(3));
        events.on_event("pod-a", async_nats::Event::SlowConsumer(3));
        assert_eq!(events.slow_consumer.load(Ordering::Relaxed), 2);
    }

    #[tokio::test]
    async fn connect_with_options_reports_connection_failure() {
        // Nothing listens on port 1; the error must surface as a BusError and
        // not hang, whatever options are supplied.
        let options = async_nats::ConnectOptions::new()
            .name("clasp-test")
            .connection_timeout(std::time::Duration::from_millis(500));
        let result =
            NatsSignalBus::connect_with_options("nats://127.0.0.1:1", "pod-a", options, 8).await;
        assert!(matches!(result, Err(BusError::Connection(_))));
    }

    // -- Integration test (requires a running NATS server) ---------------------

    #[tokio::test]
    #[ignore = "requires a NATS server at nats://localhost:4222"]
    async fn delivers_across_pods_and_prevents_loops() {
        use std::time::{Duration, SystemTime, UNIX_EPOCH};

        let url = "nats://localhost:4222";
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let subject = format!("clasp.test.{nonce}");

        let (bus_a, mut rx_a) = NatsSignalBus::connect(url, "pod-a").await.unwrap();
        let (bus_b, mut rx_b) = NatsSignalBus::connect(url, "pod-b").await.unwrap();

        // Both pods have interest in the subject.
        bus_a.subscribe(&subject).await.unwrap();
        bus_b.subscribe(&subject).await.unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;

        // A publishes; B must receive it, A must NOT (loop prevention).
        bus_a
            .publish(&subject, Bytes::from_static(b"hello"))
            .await
            .unwrap();
        bus_a.client.flush().await.unwrap();

        let got = tokio::time::timeout(Duration::from_secs(2), rx_b.recv())
            .await
            .expect("B receives within timeout")
            .expect("B inbound channel open");
        assert_eq!(got.payload, b"hello".to_vec());
        assert_eq!(got.origin, "pod-a");
        assert_eq!(got.subject, subject);

        assert!(
            tokio::time::timeout(Duration::from_millis(300), rx_a.recv())
                .await
                .is_err(),
            "A must not receive its own published signal"
        );
    }

    /// NATS delivers once per matching subscription. A bus holding both a
    /// wildcard and a literal subscription that match one publish must still
    /// hand the router exactly one signal.
    #[tokio::test]
    #[ignore = "requires a NATS server at nats://localhost:4222"]
    async fn overlapping_interest_delivers_exactly_once() {
        use std::time::{Duration, SystemTime, UNIX_EPOCH};

        let url = "nats://localhost:4222";
        // A unique root per run so reruns and parallel runs do not collide.
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let root = format!("clasptest{nonce}x{}", std::process::id());
        let wide = format!("{root}.a.>");
        let narrow = format!("{root}.a.b");

        let (receiver, mut rx) = NatsSignalBus::connect(url, format!("{root}-rx"))
            .await
            .unwrap();
        let (publisher, _rx_pub) = NatsSignalBus::connect(url, format!("{root}-tx"))
            .await
            .unwrap();

        receiver.subscribe(&wide).await.unwrap();
        receiver.subscribe(&narrow).await.unwrap();
        receiver.client.flush().await.unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;

        // Three distinct signals, all matching both subscriptions.
        for body in [&b"one"[..], b"two", b"three"] {
            publisher
                .publish(&narrow, Bytes::copy_from_slice(body))
                .await
                .unwrap();
        }
        publisher.client.flush().await.unwrap();

        // Collect everything that arrives until the bus goes quiet.
        let mut got = Vec::new();
        while let Ok(Some(signal)) =
            tokio::time::timeout(Duration::from_millis(500), rx.recv()).await
        {
            assert_eq!(signal.subject, narrow);
            assert_eq!(signal.origin, format!("{root}-tx"));
            got.push(signal.payload);
        }
        got.sort();
        let mut expected = vec![b"one".to_vec(), b"two".to_vec(), b"three".to_vec()];
        expected.sort();
        assert_eq!(
            got, expected,
            "each signal must arrive exactly once despite two matching subscriptions"
        );
    }

    /// A bus built with `connect_with_options` connects and delivers end to
    /// end, with an event callback already set on the options. This does not
    /// show that the caller's options take effect: nothing here depends on
    /// the connection name, and credentials and TLS are not exercised.
    /// `slow_consumer_events_are_counted_against_real_nats` is the one test
    /// that fails if the options are discarded, through its
    /// `subscription_capacity(1)`.
    #[tokio::test]
    #[ignore = "requires a NATS server at nats://localhost:4222"]
    async fn connect_with_options_delivers() {
        use std::time::{Duration, SystemTime, UNIX_EPOCH};

        let url = "nats://localhost:4222";
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let subject = format!("clasptest{nonce}x{}.opts", std::process::id());

        let options = async_nats::ConnectOptions::new()
            .name("clasp-bus-options-test")
            // Replaced by the bus's own callback; must not break connecting.
            .event_callback(|_| async {});
        let (receiver, mut rx) = NatsSignalBus::connect_with_options(url, "opts-rx", options, 16)
            .await
            .unwrap();
        let (publisher, _rx_pub) = NatsSignalBus::connect(url, "opts-tx").await.unwrap();

        receiver.subscribe(&subject).await.unwrap();
        receiver.client.flush().await.unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        publisher
            .publish(&subject, Bytes::from_static(b"hi"))
            .await
            .unwrap();
        publisher.client.flush().await.unwrap();

        let got = tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .expect("signal arrives")
            .expect("channel open");
        assert_eq!(got.payload, b"hi".to_vec());
        assert_eq!(receiver.slow_consumer_events(), 0);
    }

    /// A pod that does not drain its inbound channel makes the NATS client
    /// drop messages; the bus counts those slow-consumer events.
    #[tokio::test]
    #[ignore = "requires a NATS server at nats://localhost:4222"]
    async fn slow_consumer_events_are_counted_against_real_nats() {
        use std::time::{Duration, SystemTime, UNIX_EPOCH};

        let url = "nats://localhost:4222";
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let subject = format!("clasptest{nonce}x{}.slow", std::process::id());

        // A one-message client buffer and a one-signal inbound channel that
        // the test never drains: the reader stalls on the second signal.
        let options = async_nats::ConnectOptions::new().subscription_capacity(1);
        let (receiver, _rx_never_drained) =
            NatsSignalBus::connect_with_options(url, "slow-rx", options, 1)
                .await
                .unwrap();
        let (publisher, _rx_pub) = NatsSignalBus::connect(url, "slow-tx").await.unwrap();

        receiver.subscribe(&subject).await.unwrap();
        receiver.client.flush().await.unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(receiver.slow_consumer_events(), 0);

        for _ in 0..200 {
            publisher
                .publish(&subject, Bytes::from_static(b"flood"))
                .await
                .unwrap();
        }
        publisher.client.flush().await.unwrap();

        let start = std::time::Instant::now();
        while receiver.slow_consumer_events() == 0 && start.elapsed() < Duration::from_secs(5) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(
            receiver.slow_consumer_events() > 0,
            "a stalled pod should surface slow-consumer events"
        );
    }

    /// The NATS config shipped for clusters
    /// (`deploy/relay/config/nats-cluster.conf`) must let relay pods do
    /// everything the bus needs, and nothing else: no connection without
    /// credentials, signals and mailbox frames cross pods, and any other
    /// subject is refused by the server.
    #[tokio::test]
    #[ignore = "requires NATS running deploy/relay/config/nats-cluster.conf; set \
                TEST_NATS_SECURED_URL and TEST_NATS_SECURED_PASSWORD"]
    async fn shipped_cluster_config_allows_the_bus_and_nothing_else() {
        use std::time::{Duration, SystemTime, UNIX_EPOCH};

        let url = std::env::var("TEST_NATS_SECURED_URL").expect("TEST_NATS_SECURED_URL");
        let password =
            std::env::var("TEST_NATS_SECURED_PASSWORD").expect("TEST_NATS_SECURED_PASSWORD");
        let relay = || {
            async_nats::ConnectOptions::with_user_and_password("relay".into(), password.clone())
                .connection_timeout(Duration::from_secs(2))
        };
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);

        // No credentials, or the wrong password: refused.
        assert!(NatsSignalBus::connect_with_options(
            &url,
            "anonymous",
            async_nats::ConnectOptions::new().connection_timeout(Duration::from_secs(2)),
            8,
        )
        .await
        .is_err());
        assert!(NatsSignalBus::connect_with_options(
            &url,
            "wrong-password",
            async_nats::ConnectOptions::with_user_and_password("relay".into(), "nope".into())
                .connection_timeout(Duration::from_secs(2)),
            8,
        )
        .await
        .is_err());

        // A signal subject, a mailbox subject and a state-sync subject all
        // cross pods.
        let (pod_a, _rx_a) = NatsSignalBus::connect_with_options(&url, "pod-a", relay(), 64)
            .await
            .expect("relay user connects");
        let (pod_b, mut rx_b) = NatsSignalBus::connect_with_options(&url, "pod-b", relay(), 64)
            .await
            .expect("relay user connects");
        let signal = format!("clasp.permtest.n{nonce}");
        let mailbox = crate::delivery_subject(&format!("pod-b-{nonce}"));
        let state = crate::state_reply_subject(&format!("pod-b-{nonce}"));
        pod_b.subscribe(&signal).await.unwrap();
        pod_b.subscribe(&mailbox).await.unwrap();
        pod_b.subscribe(&state).await.unwrap();
        pod_b.client.flush().await.unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        pod_a
            .publish(&signal, Bytes::from_static(b"signal"))
            .await
            .unwrap();
        pod_a
            .publish(&mailbox, Bytes::from_static(b"direct"))
            .await
            .unwrap();
        pod_a
            .publish(&state, Bytes::from_static(b"state"))
            .await
            .unwrap();
        let mut got = Vec::new();
        for _ in 0..3 {
            let inbound = tokio::time::timeout(Duration::from_secs(2), rx_b.recv())
                .await
                .expect("pod B receives within timeout")
                .expect("inbound channel open");
            got.push(inbound.subject);
        }
        got.sort();
        let mut want = vec![signal.clone(), mailbox.clone(), state.clone()];
        want.sort();
        assert_eq!(got, want);

        // Any other subject: the server refuses the publish and the subscribe.
        let (errors_tx, mut errors) = mpsc::unbounded_channel::<String>();
        let raw = relay()
            .event_callback(move |event| {
                let errors_tx = errors_tx.clone();
                async move {
                    if let async_nats::Event::ServerError(err) = event {
                        let _ = errors_tx.send(err.to_string());
                    }
                }
            })
            .connect(&url)
            .await
            .expect("relay user connects");
        raw.publish(format!("other.n{nonce}"), Bytes::from_static(b"x"))
            .await
            .unwrap();
        let _denied = raw.subscribe(format!("other.n{nonce}.>")).await.unwrap();
        raw.flush().await.unwrap();
        let mut violations = 0;
        while let Ok(Some(err)) = tokio::time::timeout(Duration::from_secs(2), errors.recv()).await
        {
            if err.to_lowercase().contains("permissions violation") {
                violations += 1;
            }
            if violations == 2 {
                break;
            }
        }
        assert_eq!(
            violations, 2,
            "publish and subscribe outside clasp must be refused"
        );
    }
}
