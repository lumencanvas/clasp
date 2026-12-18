//! The queue between [`publish`](crate::SignalBus::publish) and the NATS
//! client.
//!
//! `publish` is called from a client's session path, and the NATS client's
//! own publish waits when its buffer is full, as it is while the server is
//! slow or away. So publishes are queued here and handed to the client by
//! one task, in order. The queue holds at most a fixed number of bytes;
//! past that a publish is dropped and counted, never waited on.
//!
//! While the connection is down, or the client has not taken a publish for
//! [`SEND_WAIT`], publishes are held by kind instead (see [`super::held`]):
//! the latest SET per subject, events up to the max age, no stream or
//! gesture samples. Once the client takes publishes again the held ones go
//! first. So a pod back from an outage sends what is still worth having,
//! not a backlog of old values in the order they were made.

use bytes::Bytes;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

use super::held::{Held, Item, Kind};

/// Most bytes of publishes waiting for the NATS client.
pub(super) const PUBLISH_QUEUE_BYTES: usize = 8 * 1024 * 1024;

/// How long an event (or any publish other than a SET or a sample) may wait
/// for the connection before it is dropped, unless the bus is told
/// otherwise.
pub(super) const DEFAULT_MAX_EVENT_AGE: Duration = Duration::from_secs(5);

/// How long the task waits for the client to take a publish before holding
/// it. The client stops taking them once its own buffer is full, which it
/// is while it reconnects.
const SEND_WAIT: Duration = Duration::from_millis(250);

/// How often the task looks at the connection while it holds publishes and
/// nothing new comes in.
const TICK: Duration = Duration::from_millis(100);

/// Handle on the publish queue and its task.
pub(super) struct Publisher {
    tx: mpsc::UnboundedSender<Item>,
    queued_bytes: Arc<AtomicUsize>,
    max_bytes: usize,
    dropped: AtomicU64,
    /// Publishes dropped as stale while held: replaced SETs, samples, and
    /// events past the max age.
    discarded: Arc<AtomicU64>,
    /// The max age of a held event, in milliseconds.
    max_event_age_ms: Arc<AtomicU64>,
}

/// What became of a hand-off to the client.
enum Sent {
    Done,
    Failed(async_nats::PublishError),
    /// The client did not take it within [`SEND_WAIT`]; it was not sent.
    Busy(Item),
}

async fn send(client: &async_nats::Client, item: Item) -> Sent {
    // The client's publish is a channel send, which sends nothing when
    // cancelled, so a timed-out publish can be held and sent later.
    let publish = client.publish(item.subject.clone(), item.payload.clone());
    match tokio::time::timeout(SEND_WAIT, publish).await {
        Ok(Ok(())) => Sent::Done,
        Ok(Err(e)) => Sent::Failed(e),
        Err(_) => Sent::Busy(item),
    }
}

fn connected(client: &async_nats::Client) -> bool {
    client.connection_state() == async_nats::connection::State::Connected
}

impl Publisher {
    /// Start the task that hands queued publishes to `client`. It ends once
    /// the publisher is dropped and the queue is drained.
    pub(super) fn spawn(client: async_nats::Client, origin: String, max_bytes: usize) -> Self {
        let (tx, mut rx) = mpsc::unbounded_channel::<Item>();
        let queued_bytes = Arc::new(AtomicUsize::new(0));
        let discarded = Arc::new(AtomicU64::new(0));
        let max_event_age_ms = Arc::new(AtomicU64::new(DEFAULT_MAX_EVENT_AGE.as_millis() as u64));
        let queued = Arc::clone(&queued_bytes);
        let discarded_out = Arc::clone(&discarded);
        let max_age_ms = Arc::clone(&max_event_age_ms);
        tokio::spawn(async move {
            let release = |bytes: usize| {
                queued.fetch_sub(bytes, Ordering::AcqRel);
            };
            let mut failed: u64 = 0;
            let mut on_failure = |e: async_nats::PublishError| {
                failed += 1;
                if failed.is_power_of_two() {
                    tracing::warn!(pod = %origin, failed, "NATS publish failed: {e}");
                }
            };
            let mut held = Held::default();
            // Whether the connection was down since the bus last had none
            // held, and what was sent from the held publishes and dropped
            // since then, for one line once it is over.
            let mut outage = false;
            let mut resent: u64 = 0;
            let mut dropped_before = 0;
            let mut tick = tokio::time::interval(TICK);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            let mut open = true;
            while open || !held.is_empty() {
                let incoming = tokio::select! {
                    biased;
                    item = rx.recv(), if open => match item {
                        Some(item) => Some(item),
                        None => {
                            open = false;
                            None
                        }
                    },
                    _ = tick.tick(), if !held.is_empty() => None,
                };
                let now = Instant::now();
                let max_age = Duration::from_millis(max_age_ms.load(Ordering::Relaxed));
                let up = connected(&client);
                if let Some(item) = incoming {
                    let fresh = now.saturating_duration_since(item.at) <= max_age;
                    if up && held.is_empty() && fresh {
                        let size = item.size();
                        match send(&client, item).await {
                            Sent::Done => release(size),
                            Sent::Failed(e) => {
                                on_failure(e);
                                release(size);
                            }
                            Sent::Busy(item) => release(held.hold(item)),
                        }
                    } else {
                        release(held.hold(item));
                    }
                }
                discarded_out.store(held.dropped(), Ordering::Relaxed);
                if held.is_empty() {
                    continue;
                }
                release(held.prune(now, max_age));
                outage |= !up;
                if !up {
                    if !open {
                        // Shutting down with the server away: nothing to
                        // wait for.
                        break;
                    }
                    continue;
                }
                while let Some(item) = held.next() {
                    let size = item.size();
                    match send(&client, item).await {
                        Sent::Done => {
                            resent += 1;
                            release(size);
                        }
                        Sent::Failed(e) => {
                            on_failure(e);
                            release(size);
                        }
                        Sent::Busy(item) => {
                            release(held.put_back(item));
                            break;
                        }
                    }
                }
                discarded_out.store(held.dropped(), Ordering::Relaxed);
                if held.is_empty() {
                    if outage {
                        tracing::info!(
                            pod = %origin,
                            sent = resent,
                            dropped = held.dropped() - dropped_before,
                            "NATS back: sent the latest held SETs and recent events, dropped stale ones"
                        );
                    }
                    outage = false;
                    resent = 0;
                    dropped_before = held.dropped();
                }
            }
            discarded_out.store(held.dropped(), Ordering::Relaxed);
        });
        Self {
            tx,
            queued_bytes,
            max_bytes,
            dropped: AtomicU64::new(0),
            discarded,
            max_event_age_ms,
        }
    }

    /// Queue a publish. Returns false, dropping it, if the queue is full.
    pub(super) fn push(&self, origin: &str, subject: String, payload: Bytes, kind: Kind) -> bool {
        let size = subject.len() + payload.len();
        let admitted = reserve(&self.queued_bytes, size, self.max_bytes);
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
        let item = Item {
            subject: subject.into(),
            payload,
            kind,
            at: Instant::now(),
        };
        if self.tx.send(item).is_err() {
            self.queued_bytes.fetch_sub(size, Ordering::AcqRel);
            return false;
        }
        true
    }

    /// Publishes dropped because the queue was full.
    pub(super) fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }

    /// Held publishes dropped as stale: SETs replaced by a later one,
    /// samples, events past the max age.
    pub(super) fn discarded(&self) -> u64 {
        self.discarded.load(Ordering::Relaxed)
    }

    /// Set how long an event may be held while the connection is down.
    pub(super) fn set_max_event_age(&self, age: Duration) {
        self.max_event_age_ms
            .store(age.as_millis() as u64, Ordering::Relaxed);
    }
}

/// Add `size` to `queued` if the total stays within `max`. A compare-exchange
/// loop: `fetch_update` is deprecated in current Rust and its replacement is
/// newer than the MSRV.
fn reserve(queued: &AtomicUsize, size: usize, max: usize) -> bool {
    let mut current = queued.load(Ordering::Acquire);
    loop {
        if current + size > max {
            return false;
        }
        match queued.compare_exchange_weak(
            current,
            current + size,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => return true,
            Err(actual) => current = actual,
        }
    }
}
