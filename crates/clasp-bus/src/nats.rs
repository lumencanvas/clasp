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
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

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

/// Whether a foreign signal should be forwarded to the router: true on the
/// first sighting of its `(origin, seq)`, false for a copy that arrived on
/// another matching subscription. A signal without a sequence number cannot be
/// told apart from its copies and is always forwarded.
fn is_first_copy(foreign: &Foreign, dedup: &Mutex<SignalDeduper>) -> bool {
    match foreign.seq {
        Some(seq) => dedup
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .first_sighting(&foreign.signal.origin, seq),
        None => true,
    }
}

/// Turn a raw inbound NATS payload into a deliverable signal: loop prevention
/// followed by duplicate suppression. Returns `None` for this pod's own
/// echoes, malformed payloads, and copies already forwarded.
#[cfg(test)]
fn inbound_from(
    subject: String,
    payload: &[u8],
    my_origin: &str,
    dedup: &Mutex<SignalDeduper>,
) -> Option<InboundSignal> {
    let foreign = foreign_from(subject, payload, my_origin)?;
    is_first_copy(&foreign, dedup).then_some(foreign.signal)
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
    /// Per-subject reader task handles, aborted on `unsubscribe`/drop to release
    /// the underlying NATS subscription.
    subs: Mutex<HashMap<String, JoinHandle<()>>>,
}

impl NatsSignalBus {
    /// Connect to NATS at `url`, tagging published signals with `origin` for
    /// loop prevention. Returns the bus and the inbound receiver.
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
        let client = async_nats::connect(url)
            .await
            .map_err(|e| BusError::Connection(e.to_string()))?;
        let (inbound_tx, inbound_rx) = mpsc::channel(inbound_capacity.max(1));
        let bus = Self {
            client,
            origin: origin.into(),
            inbound_tx,
            next_seq: AtomicU64::new(1),
            dedup: Arc::new(Mutex::new(SignalDeduper::new())),
            subs: Mutex::new(HashMap::new()),
        };
        Ok((bus, inbound_rx))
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
                let Some(foreign) = foreign_from(msg.subject.to_string(), &msg.payload, &origin)
                else {
                    continue;
                };
                // Take a channel slot BEFORE consulting the deduper. The
                // bounded wait applies backpressure; an error means the router
                // dropped the receiver, so the bus is shutting down.
                //
                // The order matters. Once this reader marks the signal as
                // seen, every other reader drops its copy, so this reader must
                // be certain to deliver. With the slot already held, marking
                // and sending happen with no await between them, and a reader
                // aborted by `unsubscribe` (aborts land only at an await)
                // cannot take a marked but undelivered signal down with it
                // while another subscription still wanted that signal.
                let Ok(slot) = inbound_tx.reserve().await else {
                    break;
                };
                if is_first_copy(&foreign, &dedup) {
                    slot.send(foreign.signal);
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
}
