//! Bounded, coalescing write-back queue for the DefraDB write-through store.
//!
//! The store's hot-path `set` is synchronous, so it cannot apply async
//! backpressure to a write-back channel. The original design used an unbounded
//! channel: every SET enqueued a distinct op, so a slow or stalled DefraDB
//! flush let the backlog grow without bound, a memory-blowup risk under
//! sustained writes. A bounded `mpsc` does not fix this for Param state either,
//! because a synchronous producer can only `try_send`, which drops the newest
//! value when full, exactly the value a Param consumer must keep.
//!
//! This queue bounds the backlog two ways:
//!
//! 1. Coalescing on the address key. Only the latest pending op per address is
//!    retained, so the backlog is O(distinct pending addresses) rather than
//!    O(write rate). For Param state only the latest value per address matters,
//!    so collapsing intermediates loses nothing the consumer would have kept.
//! 2. A hard `capacity` on distinct pending addresses. A pathological flood of
//!    distinct addresses cannot grow the backlog past `capacity`; when full, the
//!    oldest pending op is evicted so the newest write is never the one dropped.
//!
//! As with the transport-layer outbound queue, coalescing keeps the
//! LAST-PUSHED op per address, not the highest revision. The store pushes the
//! post-update cache state on every set, so the final flushed state matches the
//! final cache state; only intermediate revisions are skipped.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;

use clasp_core::state::ParamState;
use tokio::sync::Notify;

/// A write-back operation queued for the background DefraDB worker.
#[allow(clippy::large_enum_variant)]
pub(crate) enum WriteOp {
    Set { address: String, state: ParamState },
    Delete { address: String },
}

impl WriteOp {
    /// The address this op targets; the coalescing key.
    fn address(&self) -> &str {
        match self {
            WriteOp::Set { address, .. } => address,
            WriteOp::Delete { address } => address,
        }
    }
}

/// Outcome of pushing an op onto the queue.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum PushOutcome {
    /// Enqueued as a new pending op.
    Queued,
    /// Replaced an existing pending op for the same address.
    Coalesced,
    /// The queue was at capacity; the oldest pending op was evicted to make room.
    EvictedOldest,
}

struct Inner {
    /// Latest pending op per address.
    map: HashMap<String, WriteOp>,
    /// Address insertion order, for oldest-first draining and eviction. Holds
    /// exactly the keys present in `map`, each once: coalescing updates the
    /// value in place without reordering, and removal pops from both.
    order: VecDeque<String>,
}

/// Bounded, address-coalescing write-back queue. Producers push synchronously;
/// a single background worker drains oldest-first and flushes to DefraDB.
pub(crate) struct CoalescingWriteQueue {
    inner: Mutex<Inner>,
    notify: Notify,
    capacity: usize,
    closed: AtomicBool,
    coalesced: AtomicU64,
    evicted: AtomicU64,
}

impl CoalescingWriteQueue {
    pub(crate) fn new(capacity: usize) -> Self {
        Self {
            inner: Mutex::new(Inner {
                map: HashMap::new(),
                order: VecDeque::new(),
            }),
            notify: Notify::new(),
            capacity: capacity.max(1),
            closed: AtomicBool::new(false),
            coalesced: AtomicU64::new(0),
            evicted: AtomicU64::new(0),
        }
    }

    /// Push an op, coalescing on its address, then wake the worker.
    pub(crate) fn push(&self, op: WriteOp) -> PushOutcome {
        let outcome = {
            let mut inner = self.inner.lock().expect("write queue mutex poisoned");
            if let Some(slot) = inner.map.get_mut(op.address()) {
                *slot = op;
                self.coalesced.fetch_add(1, Ordering::Relaxed);
                PushOutcome::Coalesced
            } else {
                let mut outcome = PushOutcome::Queued;
                if inner.map.len() >= self.capacity {
                    if let Some(oldest) = inner.order.pop_front() {
                        inner.map.remove(&oldest);
                        self.evicted.fetch_add(1, Ordering::Relaxed);
                        outcome = PushOutcome::EvictedOldest;
                    }
                }
                let addr = op.address().to_string();
                inner.order.push_back(addr.clone());
                inner.map.insert(addr, op);
                outcome
            }
        };
        self.notify.notify_one();
        outcome
    }

    /// Drain up to `max` ops, oldest first.
    pub(crate) fn drain(&self, max: usize) -> Vec<WriteOp> {
        let mut inner = self.inner.lock().expect("write queue mutex poisoned");
        let n = max.min(inner.map.len());
        let mut batch = Vec::with_capacity(n);
        while batch.len() < n {
            match inner.order.pop_front() {
                Some(addr) => {
                    if let Some(op) = inner.map.remove(&addr) {
                        batch.push(op);
                    }
                }
                None => break,
            }
        }
        batch
    }

    /// Number of distinct addresses pending flush.
    pub(crate) fn pending_len(&self) -> usize {
        self.inner
            .lock()
            .expect("write queue mutex poisoned")
            .map
            .len()
    }

    /// Total pushes that replaced an existing pending op for the same address.
    pub(crate) fn coalesced_count(&self) -> u64 {
        self.coalesced.load(Ordering::Relaxed)
    }

    /// Total pending ops evicted because the queue was at capacity.
    pub(crate) fn evicted_count(&self) -> u64 {
        self.evicted.load(Ordering::Relaxed)
    }

    /// Signal the worker to drain remaining ops and exit.
    pub(crate) fn close(&self) {
        self.closed.store(true, Ordering::Relaxed);
        self.notify.notify_one();
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Relaxed)
    }

    /// Wait for the next push (or close). A permit stored by a `push` that
    /// raced ahead of this call is consumed immediately, so no wake is missed.
    pub(crate) async fn notified(&self) {
        self.notify.notified().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clasp_core::Value;

    fn set(addr: &str, v: f64) -> WriteOp {
        WriteOp::Set {
            address: addr.to_string(),
            state: ParamState::new(Value::Float(v), "t".into()),
        }
    }

    fn value_of(op: &WriteOp) -> Option<f64> {
        match op {
            WriteOp::Set { state, .. } => match state.value {
                Value::Float(f) => Some(f),
                _ => None,
            },
            WriteOp::Delete { .. } => None,
        }
    }

    #[test]
    fn coalesces_same_address_to_one_pending() {
        let q = CoalescingWriteQueue::new(1024);
        assert_eq!(q.push(set("/a", 0.0)), PushOutcome::Queued);
        for i in 1..1000 {
            assert_eq!(q.push(set("/a", i as f64)), PushOutcome::Coalesced);
        }
        // 1000 pushes to one address collapse to a single pending op.
        assert_eq!(q.pending_len(), 1);
        assert_eq!(q.coalesced_count(), 999);
        assert_eq!(q.evicted_count(), 0);
    }

    #[test]
    fn coalescing_keeps_latest_value() {
        let q = CoalescingWriteQueue::new(16);
        q.push(set("/a", 1.0));
        q.push(set("/a", 2.0));
        q.push(set("/a", 3.0));
        let batch = q.drain(16);
        assert_eq!(batch.len(), 1);
        assert_eq!(value_of(&batch[0]), Some(3.0));
    }

    #[test]
    fn later_op_wins_regardless_of_kind() {
        let q = CoalescingWriteQueue::new(16);
        q.push(set("/a", 1.0));
        q.push(WriteOp::Delete {
            address: "/a".to_string(),
        });
        let batch = q.drain(16);
        assert_eq!(batch.len(), 1);
        assert!(matches!(batch[0], WriteOp::Delete { .. }));
    }

    #[test]
    fn bounds_distinct_addresses_at_capacity() {
        let q = CoalescingWriteQueue::new(8);
        for i in 0..100 {
            q.push(set(&format!("/a{i}"), i as f64));
        }
        // A flood of distinct addresses cannot grow past capacity.
        assert_eq!(q.pending_len(), 8);
        assert_eq!(q.evicted_count(), 92);
        assert_eq!(q.coalesced_count(), 0);
    }

    #[test]
    fn drains_oldest_first() {
        let q = CoalescingWriteQueue::new(16);
        q.push(set("/a", 0.0));
        q.push(set("/b", 1.0));
        q.push(set("/c", 2.0));

        let first = q.drain(2);
        assert_eq!(first.len(), 2);
        assert_eq!(value_of(&first[0]), Some(0.0));
        assert_eq!(value_of(&first[1]), Some(1.0));
        assert_eq!(q.pending_len(), 1);

        let rest = q.drain(16);
        assert_eq!(rest.len(), 1);
        assert_eq!(value_of(&rest[0]), Some(2.0));
        assert!(q.drain(16).is_empty());
    }

    #[test]
    fn newest_survives_eviction_under_capacity_pressure() {
        let q = CoalescingWriteQueue::new(2);
        q.push(set("/a", 0.0));
        q.push(set("/b", 1.0));
        // /c evicts the oldest (/a), not itself.
        assert_eq!(q.push(set("/c", 2.0)), PushOutcome::EvictedOldest);
        let batch = q.drain(16);
        let addrs: Vec<&str> = batch.iter().map(|op| op.address()).collect();
        assert_eq!(addrs, ["/b", "/c"]);
    }

    #[tokio::test]
    async fn notified_returns_after_close() {
        let q = CoalescingWriteQueue::new(4);
        q.close();
        assert!(q.is_closed());
        // close stored a permit, so notified resolves immediately.
        q.notified().await;
    }
}
