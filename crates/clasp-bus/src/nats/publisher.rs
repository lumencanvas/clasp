//! The queue between [`publish`](crate::SignalBus::publish) and the NATS
//! client.
//!
//! `publish` is called from a client's session path, and the NATS client's
//! own publish waits when its buffer is full, as it is while the server is
//! slow or away. So publishes are queued here and handed to the client by
//! one task, in order. The queue holds at most a fixed number of bytes;
//! past that a publish is dropped and counted, never waited on.

use bytes::Bytes;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use tokio::sync::mpsc;

/// Most bytes of publishes waiting for the NATS client.
pub(super) const PUBLISH_QUEUE_BYTES: usize = 8 * 1024 * 1024;

/// Handle on the publish queue and its task.
pub(super) struct Publisher {
    tx: mpsc::UnboundedSender<(String, Bytes)>,
    queued_bytes: Arc<AtomicUsize>,
    max_bytes: usize,
    dropped: AtomicU64,
}

impl Publisher {
    /// Start the task that hands queued publishes to `client`. It ends once
    /// the publisher is dropped and the queue is drained.
    pub(super) fn spawn(client: async_nats::Client, origin: String, max_bytes: usize) -> Self {
        let (tx, mut rx) = mpsc::unbounded_channel::<(String, Bytes)>();
        let queued_bytes = Arc::new(AtomicUsize::new(0));
        let queued = Arc::clone(&queued_bytes);
        tokio::spawn(async move {
            let mut failed: u64 = 0;
            while let Some((subject, payload)) = rx.recv().await {
                let size = subject.len() + payload.len();
                if let Err(e) = client.publish(subject, payload).await {
                    failed += 1;
                    if failed.is_power_of_two() {
                        tracing::warn!(pod = %origin, failed, "NATS publish failed: {e}");
                    }
                }
                queued.fetch_sub(size, Ordering::AcqRel);
            }
        });
        Self {
            tx,
            queued_bytes,
            max_bytes,
            dropped: AtomicU64::new(0),
        }
    }

    /// Queue a publish. Returns false, dropping it, if the queue is full.
    pub(super) fn push(&self, origin: &str, subject: String, payload: Bytes) -> bool {
        let size = subject.len() + payload.len();
        let admitted = self
            .queued_bytes
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |queued| {
                (queued + size <= self.max_bytes).then_some(queued + size)
            })
            .is_ok();
        if !admitted {
            let dropped = self.dropped.fetch_add(1, Ordering::Relaxed) + 1;
            if dropped.is_power_of_two() {
                tracing::warn!(
                    pod = %origin,
                    dropped,
                    "NATS publish queue full: cross-pod signals are being dropped"
                );
            }
            return false;
        }
        if self.tx.send((subject, payload)).is_err() {
            self.queued_bytes.fetch_sub(size, Ordering::AcqRel);
            return false;
        }
        true
    }

    /// Publishes dropped because the queue was full.
    pub(super) fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }
}
