//! Per-connection outbound queue with a signal-type-aware drop policy.
//!
//! The default per-connection mailbox is a plain bounded FIFO: when it fills, the
//! newest message is dropped. That is the wrong behavior for some signal types.
//! A parameter only cares about its latest value, so an older queued value for the
//! same address is redundant. A high-rate stream cares about the real-time tail,
//! so the oldest queued sample is the one to drop, not the newest.
//!
//! [`OutboundQueue`] is the pure, synchronous data structure that implements those
//! policies. It is deliberately free of any async or transport machinery (no
//! channels, no `Notify`, no sockets) so the policy logic can be tested in
//! isolation. The async wiring (waking a drain task, applying backpressure for
//! reliable messages) lives in the transport that owns the queue.
//!
//! The queue is signal-agnostic: callers pass a [`DropPolicy`] and an optional
//! coalesce key (the router maps a CLASP signal type and address onto these), so
//! this type carries no dependency on the CLASP signal model.

use std::collections::VecDeque;
use std::sync::Arc;

/// What an [`OutboundQueue`] does with a message when the queue is full.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropPolicy {
    /// Keep only the latest message per coalesce key. A newer message with a key
    /// already present in the queue replaces the older one in place. When the
    /// queue is full and the key is not already present, the oldest message is
    /// dropped to make room. Intended for parameters (latest value per address).
    Coalesce,
    /// Drop the oldest queued message to make room for the new one. Keeps the
    /// real-time tail. Intended for streams, gestures, and timelines.
    DropOldest,
    /// Reject the new message, leaving the queue unchanged. Intended for events
    /// (and the default), where the drop is surfaced to the caller so a
    /// persistently slow consumer can be disconnected rather than silently lose
    /// events.
    DropNewest,
    /// Never drop. When the queue is full the caller is told to apply backpressure
    /// instead. Intended for control messages (welcome, snapshot, error) that must
    /// be delivered.
    Reliable,
}

/// The result of [`OutboundQueue::push`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PushOutcome {
    /// The message was appended to the queue.
    Queued,
    /// The message replaced an older message with the same coalesce key. The
    /// older message will not be delivered.
    Coalesced,
    /// The queue was full; the oldest message was dropped to make room for the
    /// new one.
    DroppedOldest,
    /// The queue was full and the new message was rejected (not queued).
    Rejected,
    /// The queue was full and the policy is [`DropPolicy::Reliable`]; the caller
    /// must apply backpressure and retry rather than drop.
    WouldBlock,
}

struct Entry<T> {
    data: T,
    /// Bytes this message counts against the queue's byte limit.
    bytes: usize,
    /// Coalesce key (e.g. a parameter address). Only consulted for
    /// [`DropPolicy::Coalesce`].
    key: Option<Arc<str>>,
}

/// A bounded per-connection outbound queue that applies a [`DropPolicy`] when
/// full. Messages drain in FIFO order; coalescing replaces a queued message in
/// place, so it keeps its position rather than jumping to the back.
///
/// The queue is full when it holds `capacity` messages or when the next
/// message would take it past `max_bytes`, as measured by its size function.
/// What waits in an outbound queue.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Queued {
    pub messages: usize,
    pub bytes: usize,
}

pub struct OutboundQueue<T> {
    items: VecDeque<Entry<T>>,
    capacity: usize,
    bytes: usize,
    max_bytes: usize,
    size_of: fn(&T) -> usize,
}

impl<T> OutboundQueue<T> {
    /// Create a queue holding at most `capacity` messages. A capacity of zero is
    /// treated as one so the queue can always hold a single message.
    pub fn new(capacity: usize) -> Self {
        Self::with_byte_limit(capacity, usize::MAX, |_| 0)
    }

    /// As [`new`](Self::new), and also full when queued messages would
    /// exceed `max_bytes`, each measured by `size_of`.
    pub fn with_byte_limit(capacity: usize, max_bytes: usize, size_of: fn(&T) -> usize) -> Self {
        Self {
            items: VecDeque::new(),
            capacity: capacity.max(1),
            bytes: 0,
            max_bytes,
            size_of,
        }
    }

    /// Bytes currently queued, as measured by the size function.
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    fn fits(&self, bytes: usize) -> bool {
        self.items.len() < self.capacity && self.bytes.saturating_add(bytes) <= self.max_bytes
    }

    fn append(&mut self, data: T, bytes: usize, key: Option<Arc<str>>) {
        self.bytes += bytes;
        self.items.push_back(Entry { data, bytes, key });
    }

    /// Number of queued messages.
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Messages and bytes queued.
    pub fn queued(&self) -> Queued {
        Queued {
            messages: self.items.len(),
            bytes: self.bytes,
        }
    }

    /// Whether the queue is empty.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Whether the queue is at capacity, by count or by bytes.
    pub fn is_full(&self) -> bool {
        self.items.len() >= self.capacity || self.bytes >= self.max_bytes
    }

    /// The configured capacity.
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// Push a message under the given policy, returning what happened.
    ///
    /// `key` is the coalesce key and is only used for [`DropPolicy::Coalesce`].
    pub fn push(&mut self, data: T, policy: DropPolicy, key: Option<Arc<str>>) -> PushOutcome {
        let bytes = (self.size_of)(&data);
        // Coalesce first: replace an existing same-key message in place. This
        // applies whether or not the queue is full, so a fast parameter stream to
        // a slow consumer collapses to its latest value without growing the queue.
        if policy == DropPolicy::Coalesce {
            if let Some(ref k) = key {
                if let Some(entry) = self
                    .items
                    .iter_mut()
                    .find(|e| e.key.as_deref() == Some(k.as_ref()))
                {
                    self.bytes = self.bytes - entry.bytes + bytes;
                    entry.data = data;
                    entry.bytes = bytes;
                    return PushOutcome::Coalesced;
                }
            }
        }

        if self.fits(bytes) {
            self.append(data, bytes, key);
            return PushOutcome::Queued;
        }

        // Full: apply the policy.
        match policy {
            DropPolicy::DropNewest => PushOutcome::Rejected,
            DropPolicy::Reliable => PushOutcome::WouldBlock,
            // Coalesce with no existing key falls back to dropping the oldest, so
            // the freshest state is what survives.
            DropPolicy::DropOldest | DropPolicy::Coalesce => {
                while !self.items.is_empty() && !self.fits(bytes) {
                    self.pop_front();
                }
                self.append(data, bytes, key);
                PushOutcome::DroppedOldest
            }
        }
    }

    /// Append a message past the count and byte limits, as long as the
    /// queue's bytes stay within `hard_max_bytes`. Used by the owning
    /// transport for [`DropPolicy::Reliable`] messages, which are never
    /// dropped: `false` means the peer is too far behind to keep.
    pub fn push_reliable(&mut self, data: T, hard_max_bytes: usize) -> bool {
        let bytes = (self.size_of)(&data);
        if !self.items.is_empty() && self.bytes.saturating_add(bytes) > hard_max_bytes {
            return false;
        }
        self.append(data, bytes, None);
        true
    }

    /// Force-append a message ignoring every limit. Only for messages that
    /// cost nothing to speak of, such as a keepalive ping.
    pub fn push_unbounded(&mut self, data: T, key: Option<Arc<str>>) {
        let bytes = (self.size_of)(&data);
        self.append(data, bytes, key);
    }

    /// Remove and return the oldest message, or `None` if empty.
    pub fn pop_front(&mut self) -> Option<T> {
        let entry = self.items.pop_front()?;
        self.bytes -= entry.bytes;
        Some(entry.data)
    }

    /// Drain every queued message in FIFO order into a `Vec`. Used to pull the
    /// whole backlog out under one lock before writing it to the socket.
    pub fn take_all(&mut self) -> Vec<T> {
        self.bytes = 0;
        self.items.drain(..).map(|e| e.data).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(s: &str) -> Option<Arc<str>> {
        Some(Arc::from(s))
    }

    #[test]
    fn queued_counts_messages_and_bytes() {
        let mut q: OutboundQueue<Vec<u8>> = OutboundQueue::with_byte_limit(10, 1000, Vec::len);
        q.push(vec![0; 30], DropPolicy::DropNewest, None);
        q.push(vec![0; 12], DropPolicy::Coalesce, key("/a"));
        q.push(vec![0; 5], DropPolicy::Coalesce, key("/a"));
        assert_eq!(
            q.queued(),
            Queued {
                messages: 2,
                bytes: 35
            }
        );
        q.pop_front();
        assert_eq!(q.queued().bytes, 5);
    }

    #[test]
    fn queues_until_full_then_rejects_newest() {
        let mut q: OutboundQueue<i32> = OutboundQueue::new(2);
        assert_eq!(q.push(1, DropPolicy::DropNewest, None), PushOutcome::Queued);
        assert_eq!(q.push(2, DropPolicy::DropNewest, None), PushOutcome::Queued);
        assert!(q.is_full());
        // Full: the new message is rejected, the queue is unchanged.
        assert_eq!(
            q.push(3, DropPolicy::DropNewest, None),
            PushOutcome::Rejected
        );
        assert_eq!(q.take_all(), vec![1, 2]);
    }

    #[test]
    fn drop_oldest_evicts_front_and_keeps_tail() {
        let mut q: OutboundQueue<i32> = OutboundQueue::new(3);
        for v in [1, 2, 3] {
            assert_eq!(q.push(v, DropPolicy::DropOldest, None), PushOutcome::Queued);
        }
        // Full: pushing evicts the oldest (1) and appends the new (4).
        assert_eq!(
            q.push(4, DropPolicy::DropOldest, None),
            PushOutcome::DroppedOldest
        );
        assert_eq!(
            q.push(5, DropPolicy::DropOldest, None),
            PushOutcome::DroppedOldest
        );
        // The real-time tail survives.
        assert_eq!(q.take_all(), vec![3, 4, 5]);
    }

    #[test]
    fn coalesce_replaces_in_place_and_keeps_position() {
        let mut q: OutboundQueue<i32> = OutboundQueue::new(8);
        assert_eq!(
            q.push(10, DropPolicy::Coalesce, key("/a")),
            PushOutcome::Queued
        );
        assert_eq!(
            q.push(20, DropPolicy::Coalesce, key("/b")),
            PushOutcome::Queued
        );
        // A newer value for /a replaces the older one in its original slot.
        assert_eq!(
            q.push(11, DropPolicy::Coalesce, key("/a")),
            PushOutcome::Coalesced
        );
        assert_eq!(
            q.push(12, DropPolicy::Coalesce, key("/a")),
            PushOutcome::Coalesced
        );
        // /a keeps its position ahead of /b, with only the latest value.
        assert_eq!(q.take_all(), vec![12, 20]);
    }

    #[test]
    fn coalesce_distinct_keys_all_queue() {
        let mut q: OutboundQueue<i32> = OutboundQueue::new(8);
        assert_eq!(
            q.push(1, DropPolicy::Coalesce, key("/a")),
            PushOutcome::Queued
        );
        assert_eq!(
            q.push(2, DropPolicy::Coalesce, key("/b")),
            PushOutcome::Queued
        );
        assert_eq!(
            q.push(3, DropPolicy::Coalesce, key("/c")),
            PushOutcome::Queued
        );
        assert_eq!(q.len(), 3);
        assert_eq!(q.take_all(), vec![1, 2, 3]);
    }

    #[test]
    fn coalesce_when_full_with_new_key_drops_oldest() {
        let mut q: OutboundQueue<i32> = OutboundQueue::new(2);
        q.push(1, DropPolicy::Coalesce, key("/a"));
        q.push(2, DropPolicy::Coalesce, key("/b"));
        assert!(q.is_full());
        // No slot for /c and full: drop the oldest so the freshest state wins.
        assert_eq!(
            q.push(3, DropPolicy::Coalesce, key("/c")),
            PushOutcome::DroppedOldest
        );
        assert_eq!(q.take_all(), vec![2, 3]);
    }

    #[test]
    fn coalesce_when_full_still_replaces_existing_key() {
        let mut q: OutboundQueue<i32> = OutboundQueue::new(2);
        q.push(1, DropPolicy::Coalesce, key("/a"));
        q.push(2, DropPolicy::Coalesce, key("/b"));
        assert!(q.is_full());
        // /a is present, so coalescing replaces it even though the queue is full;
        // nothing is dropped.
        assert_eq!(
            q.push(99, DropPolicy::Coalesce, key("/a")),
            PushOutcome::Coalesced
        );
        assert_eq!(q.take_all(), vec![99, 2]);
    }

    #[test]
    fn reliable_signals_backpressure_when_full() {
        let mut q: OutboundQueue<i32> = OutboundQueue::new(1);
        assert_eq!(q.push(1, DropPolicy::Reliable, None), PushOutcome::Queued);
        assert!(q.is_full());
        // Reliable never drops; the caller is told to back off.
        assert_eq!(
            q.push(2, DropPolicy::Reliable, None),
            PushOutcome::WouldBlock
        );
        // The queue is unchanged.
        assert_eq!(q.take_all(), vec![1]);
    }

    #[test]
    fn push_unbounded_exceeds_capacity() {
        let mut q: OutboundQueue<i32> = OutboundQueue::new(1);
        q.push(1, DropPolicy::Reliable, None);
        q.push_unbounded(2, None);
        // Admitted past capacity for a reliable control message.
        assert_eq!(q.len(), 2);
        assert_eq!(q.take_all(), vec![1, 2]);
    }

    #[test]
    fn mixed_policies_preserve_fifo_order() {
        let mut q: OutboundQueue<i32> = OutboundQueue::new(8);
        q.push(1, DropPolicy::Reliable, None);
        q.push(2, DropPolicy::Coalesce, key("/a"));
        q.push(3, DropPolicy::DropOldest, None);
        q.push(4, DropPolicy::DropNewest, None);
        assert_eq!(q.take_all(), vec![1, 2, 3, 4]);
    }

    #[test]
    fn pop_front_drains_in_order() {
        let mut q: OutboundQueue<i32> = OutboundQueue::new(4);
        q.push(1, DropPolicy::DropNewest, None);
        q.push(2, DropPolicy::DropNewest, None);
        assert_eq!(q.pop_front(), Some(1));
        assert_eq!(q.pop_front(), Some(2));
        assert_eq!(q.pop_front(), None);
        assert!(q.is_empty());
    }

    #[test]
    fn zero_capacity_treated_as_one() {
        let mut q: OutboundQueue<i32> = OutboundQueue::new(0);
        assert_eq!(q.capacity(), 1);
        assert_eq!(q.push(1, DropPolicy::DropNewest, None), PushOutcome::Queued);
        assert_eq!(
            q.push(2, DropPolicy::DropNewest, None),
            PushOutcome::Rejected
        );
    }

    fn sized(max_bytes: usize) -> OutboundQueue<Vec<u8>> {
        OutboundQueue::with_byte_limit(100, max_bytes, |v| v.len())
    }

    #[test]
    fn the_byte_limit_rejects_or_evicts_by_policy() {
        let mut q = sized(10);
        assert_eq!(
            q.push(vec![0; 4], DropPolicy::DropNewest, None),
            PushOutcome::Queued
        );
        assert_eq!(
            q.push(vec![1; 4], DropPolicy::DropNewest, None),
            PushOutcome::Queued
        );
        assert_eq!(q.bytes(), 8);
        assert_eq!(
            q.push(vec![2; 4], DropPolicy::DropNewest, None),
            PushOutcome::Rejected
        );
        // Making room for 8 bytes drops both older messages.
        assert_eq!(
            q.push(vec![3; 8], DropPolicy::DropOldest, None),
            PushOutcome::DroppedOldest
        );
        assert_eq!(q.len(), 1);
        assert_eq!(q.bytes(), 8);
    }

    #[test]
    fn coalescing_and_draining_keep_the_byte_count() {
        let mut q = sized(100);
        q.push(vec![0; 10], DropPolicy::Coalesce, key("/a"));
        q.push(vec![0; 5], DropPolicy::Coalesce, key("/b"));
        q.push(vec![0; 30], DropPolicy::Coalesce, key("/a"));
        assert_eq!(q.bytes(), 35);
        assert_eq!(q.pop_front().map(|v| v.len()), Some(30));
        assert_eq!(q.bytes(), 5);
        q.take_all();
        assert_eq!(q.bytes(), 0);
    }

    #[test]
    fn reliable_messages_pass_the_soft_limit_up_to_the_hard_one() {
        let mut q = sized(10);
        q.push(vec![0; 10], DropPolicy::DropNewest, None);
        assert!(q.push_reliable(vec![1; 10], 25));
        assert!(!q.push_reliable(vec![2; 10], 25));
        assert_eq!(q.bytes(), 20);
        // A message larger than the hard limit still goes into an empty
        // queue, or it could never be sent.
        let mut empty = sized(10);
        assert!(empty.push_reliable(vec![0; 50], 25));
    }
}
