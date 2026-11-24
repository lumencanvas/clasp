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

use std::collections::HashMap;
use std::sync::Mutex;

use async_trait::async_trait;
use bytes::Bytes;
use futures::StreamExt;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::bus::{BusError, BusResult, InboundSignal, SignalBus};

/// Default inbound channel capacity. Bounded so a slow local fanout applies
/// backpressure to the reader task (and in turn lets NATS surface this pod as a
/// slow consumer) rather than growing unbounded.
const DEFAULT_INBOUND_CAPACITY: usize = 1024;

/// Loop-prevention envelope: wraps each signal with its originating pod id.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct BusEnvelope {
    /// Originating pod id.
    origin: String,
    /// The encoded CLASP message (a `Publish`).
    payload: Vec<u8>,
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
}

/// Turn a raw inbound NATS payload into a deliverable signal, applying loop
/// prevention: returns `None` for this pod's own echoed signals and for
/// malformed payloads.
fn inbound_from(subject: String, payload: &[u8], my_origin: &str) -> Option<InboundSignal> {
    let envelope = BusEnvelope::decode(payload).ok()?;
    if envelope.origin == my_origin {
        return None;
    }
    Some(InboundSignal {
        subject,
        origin: envelope.origin,
        payload: envelope.payload,
    })
}

/// NATS-backed signal bus. Created with [`NatsSignalBus::connect`], which also
/// returns the inbound receiver the router drains to fan received signals out
/// to local subscribers.
pub struct NatsSignalBus {
    client: async_nats::Client,
    origin: String,
    inbound_tx: mpsc::Sender<InboundSignal>,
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
        let handle = tokio::spawn(async move {
            while let Some(msg) = subscriber.next().await {
                if let Some(signal) = inbound_from(msg.subject.to_string(), &msg.payload, &origin) {
                    // Bounded send applies backpressure; an error means the
                    // router dropped the receiver, so the bus is shutting down.
                    if inbound_tx.send(signal).await.is_err() {
                        break;
                    }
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
        };
        let bytes = env.encode().unwrap();
        let back = BusEnvelope::decode(&bytes).unwrap();
        assert_eq!(back.origin, "pod-a");
        assert_eq!(back.payload, vec![1, 2, 3, 0xff, 0x00]);
    }

    #[test]
    fn decode_rejects_truncated() {
        let env = BusEnvelope {
            origin: "x".into(),
            payload: vec![1, 2, 3, 4, 5],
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
        };
        let bytes = env.encode().unwrap();
        assert!(inbound_from("clasp.a".into(), &bytes, "me").is_none());
    }

    #[test]
    fn inbound_passes_foreign_origin() {
        let env = BusEnvelope {
            origin: "other".into(),
            payload: b"sig".to_vec(),
        };
        let bytes = env.encode().unwrap();
        let got = inbound_from("clasp.a".into(), &bytes, "me").expect("deliver foreign signal");
        assert_eq!(got.subject, "clasp.a");
        assert_eq!(got.origin, "other", "the publisher's pod id is carried");
        assert_eq!(got.payload, b"sig".to_vec());
    }

    #[test]
    fn inbound_drops_malformed() {
        assert!(inbound_from("clasp.a".into(), b"\xff\xff not msgpack", "me").is_none());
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
}
