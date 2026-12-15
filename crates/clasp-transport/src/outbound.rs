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

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

/// What an [`OutboundQueue`] does with a message when the queue is full.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropPolicy {
    /// Keep only the latest message per coalesce key. A newer message with a key
    /// already present in the queue replaces the older one in place, unless a
    /// reliable message was queued after the older one: then it queues behind
    /// that message, which may hold a value in between. When the queue is
    /// full and nothing is replaced, it makes room as [`DropOldest`] does.
    /// Intended for parameters (latest value per address).
    ///
    /// [`DropOldest`]: DropPolicy::DropOldest
    Coalesce,
    /// Drop the oldest queued [`Coalesce`] or `DropOldest` message to make
    /// room for the new one. Keeps the real-time tail. Reliable messages and
    /// [`DropNewest`] ones are never dropped to make room: when they alone
    /// fill the queue, the new message is rejected. Intended for streams,
    /// gestures, and timelines.
    ///
    /// [`Coalesce`]: DropPolicy::Coalesce
    /// [`DropNewest`]: DropPolicy::DropNewest
    DropOldest,
    /// Reject the new message, leaving the queue unchanged. Once queued it is
    /// never dropped to make room or replaced. Intended for events (and the
    /// default), where the drop is surfaced to the caller so a persistently
    /// slow consumer can be disconnected rather than silently lose events.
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
    /// The queue was full; the oldest droppable messages were dropped to make
    /// room for the new one.
    DroppedOldest,
    /// The queue was full and the new message was rejected (not queued):
    /// a [`DropPolicy::DropNewest`] message, or a droppable one when the
    /// messages that are never dropped fill the queue on their own.
    Rejected,
    /// The queue was full and the policy is [`DropPolicy::Reliable`]; the caller
    /// must apply backpressure and retry rather than drop.
    WouldBlock,
}

struct Entry<T> {
    data: T,
    /// Bytes this message counts against the queue's byte limit.
    bytes: usize,
    /// Coalesce key (e.g. a parameter address). Only kept for droppable
    /// messages, and only consulted for [`DropPolicy::Coalesce`].
    key: Option<Arc<str>>,
    /// Place in the queue's FIFO order, across both lanes.
    order: u64,
}

/// What waits in an outbound queue.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Queued {
    pub messages: usize,
    pub bytes: usize,
}

/// Above this many queued droppable messages a coalesce key is found
/// through an index instead of a scan. A queue that keeps up stays below it
/// and pays nothing for the index; a full one (a slow client, 1000
/// messages) would otherwise scan every entry on every push.
const INDEX_FROM: usize = 32;

/// A bounded per-connection outbound queue that applies a [`DropPolicy`] when
/// full. Messages drain in FIFO order; coalescing replaces a queued message in
/// place, so it keeps its position rather than jumping to the back.
///
/// The queue is full when it holds `capacity` messages or when the next
/// message would take it past `max_bytes`, as measured by its size function.
///
/// Messages sit in two lanes merged by their order on the way out: those
/// that may be replaced or dropped to make room ([`DropPolicy::Coalesce`]
/// and [`DropPolicy::DropOldest`]), and those that never are (reliable
/// messages, [`DropPolicy::DropNewest`] events, keepalives). So making room
/// never costs a reply or an event, and finds the oldest droppable message
/// at the front of its lane.
pub struct OutboundQueue<T> {
    /// Messages never replaced or dropped to make room.
    kept: VecDeque<Entry<T>>,
    /// Messages a newer one may replace or drop to make room.
    droppable: VecDeque<Entry<T>>,
    /// Sequence number of `droppable[0]`. An entry's sequence number,
    /// `head + its position`, stays the same while it is queued.
    head: u64,
    /// The order the next message takes.
    next_order: u64,
    /// Order of the last reliable message. A value is never folded into a
    /// slot ahead of it: a reliable message (a snapshot, a reply) may carry
    /// a value newer than the slot's and older than the one coming in.
    barrier: u64,
    /// Coalesce key to the sequence number of the newest droppable entry
    /// with that key, and how many droppable entries have it. Built when
    /// that lane grows past [`INDEX_FROM`], dropped when it empties.
    index: Option<HashMap<Arc<str>, (u64, usize)>>,
    capacity: usize,
    bytes: usize,
    /// Bytes in the droppable lane.
    droppable_bytes: usize,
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
            kept: VecDeque::new(),
            droppable: VecDeque::new(),
            head: 0,
            next_order: 1,
            barrier: 0,
            index: None,
            capacity: capacity.max(1),
            bytes: 0,
            droppable_bytes: 0,
            max_bytes,
            size_of,
        }
    }

    /// Bytes currently queued, as measured by the size function.
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    fn fits(&self, bytes: usize) -> bool {
        self.len() < self.capacity && self.bytes.saturating_add(bytes) <= self.max_bytes
    }

    /// Whether a message of `bytes` would fit once every droppable message
    /// is gone.
    fn fits_without_droppable(&self, bytes: usize) -> bool {
        self.kept.len() < self.capacity
            && (self.bytes - self.droppable_bytes).saturating_add(bytes) <= self.max_bytes
    }

    fn take_order(&mut self) -> u64 {
        let order = self.next_order;
        self.next_order += 1;
        order
    }

    fn keep(&mut self, data: T, bytes: usize) {
        let order = self.take_order();
        self.bytes += bytes;
        self.kept.push_back(Entry {
            data,
            bytes,
            key: None,
            order,
        });
    }

    fn append_droppable(&mut self, data: T, bytes: usize, key: Option<Arc<str>>) {
        let order = self.take_order();
        self.bytes += bytes;
        self.droppable_bytes += bytes;
        let entry = Entry {
            data,
            bytes,
            key,
            order,
        };
        match (self.index.as_mut(), entry.key.as_ref()) {
            (Some(index), Some(k)) => {
                let seq = self.head + self.droppable.len() as u64;
                let slot = index.entry(Arc::clone(k)).or_insert((seq, 0));
                slot.0 = seq;
                slot.1 += 1;
            }
            (None, _) if self.droppable.len() >= INDEX_FROM => {
                self.droppable.push_back(entry);
                self.build_index();
                return;
            }
            _ => {}
        }
        self.droppable.push_back(entry);
    }

    #[cold]
    #[inline(never)]
    fn build_index(&mut self) {
        let mut index: HashMap<Arc<str>, (u64, usize)> =
            HashMap::with_capacity(self.droppable.len());
        for (position, entry) in self.droppable.iter().enumerate() {
            if let Some(key) = &entry.key {
                let slot = index.entry(Arc::clone(key)).or_insert((0, 0));
                slot.0 = self.head + position as u64;
                slot.1 += 1;
            }
        }
        self.index = Some(index);
    }

    /// Take the oldest droppable message out.
    fn pop_droppable(&mut self) -> Option<Entry<T>> {
        let entry = self.droppable.pop_front()?;
        self.head += 1;
        self.bytes -= entry.bytes;
        self.droppable_bytes -= entry.bytes;
        if self.index.is_some() {
            self.unindex(&entry);
        }
        Some(entry)
    }

    /// Take `entry`, just popped from the front of the droppable lane, out
    /// of the index.
    #[inline(never)]
    fn unindex(&mut self, entry: &Entry<T>) {
        if self.droppable.is_empty() {
            self.index = None;
        } else if let (Some(index), Some(key)) = (self.index.as_mut(), entry.key.as_ref()) {
            // The entry was the oldest with its key, so the newest one the
            // index points at is still queued unless this was the last.
            if let Some(slot) = index.get_mut(key) {
                slot.1 -= 1;
                if slot.1 == 0 {
                    index.remove(key);
                }
            }
        }
    }

    /// The position in the droppable lane of the newest entry with `key`.
    fn newest_with(&self, key: &str) -> Option<usize> {
        match &self.index {
            Some(index) => {
                let position = (index.get(key)?.0 - self.head) as usize;
                debug_assert_eq!(self.droppable[position].key.as_deref(), Some(key));
                Some(position)
            }
            None => self
                .droppable
                .iter()
                .rposition(|e| e.key.as_deref() == Some(key)),
        }
    }

    /// Number of queued messages.
    pub fn len(&self) -> usize {
        self.kept.len() + self.droppable.len()
    }

    /// Messages and bytes queued.
    pub fn queued(&self) -> Queued {
        Queued {
            messages: self.len(),
            bytes: self.bytes,
        }
    }

    /// Whether the queue is empty.
    pub fn is_empty(&self) -> bool {
        self.kept.is_empty() && self.droppable.is_empty()
    }

    /// Whether the queue is at capacity, by count or by bytes.
    pub fn is_full(&self) -> bool {
        self.len() >= self.capacity || self.bytes >= self.max_bytes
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
        match policy {
            DropPolicy::DropNewest | DropPolicy::Reliable => {
                if !self.fits(bytes) {
                    return if policy == DropPolicy::Reliable {
                        PushOutcome::WouldBlock
                    } else {
                        PushOutcome::Rejected
                    };
                }
                if policy == DropPolicy::Reliable {
                    self.barrier = self.next_order;
                }
                self.keep(data, bytes);
                PushOutcome::Queued
            }
            DropPolicy::Coalesce | DropPolicy::DropOldest => {
                // Coalesce first: replace the newest same-key message in
                // place, full or not, so a fast parameter stream to a slow
                // consumer collapses to its latest value without growing
                // the queue. Not past a reliable message queued after it.
                if policy == DropPolicy::Coalesce {
                    if let Some(position) = key.as_deref().and_then(|k| self.newest_with(k)) {
                        let entry = &mut self.droppable[position];
                        if entry.order > self.barrier {
                            self.bytes = self.bytes - entry.bytes + bytes;
                            self.droppable_bytes = self.droppable_bytes - entry.bytes + bytes;
                            entry.data = data;
                            entry.bytes = bytes;
                            return PushOutcome::Coalesced;
                        }
                    }
                }
                if self.fits(bytes) {
                    self.append_droppable(data, bytes, key);
                    return PushOutcome::Queued;
                }
                // Full: room can only come from older droppable messages.
                // If dropping them all would not make enough, drop none.
                if !self.kept.is_empty() && !self.fits_without_droppable(bytes) {
                    return PushOutcome::Rejected;
                }
                while !self.droppable.is_empty() && !self.fits(bytes) {
                    self.pop_droppable();
                }
                self.append_droppable(data, bytes, key);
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
        if !self.is_empty() && self.bytes.saturating_add(bytes) > hard_max_bytes {
            return false;
        }
        self.barrier = self.next_order;
        self.keep(data, bytes);
        true
    }

    /// Force-append a message ignoring every limit. Only for messages that
    /// cost nothing to speak of, such as a keepalive ping. It is never
    /// replaced or dropped to make room, so `_key` is not used.
    pub fn push_unbounded(&mut self, data: T, _key: Option<Arc<str>>) {
        let bytes = (self.size_of)(&data);
        self.keep(data, bytes);
    }

    /// Remove and return the oldest message, or `None` if empty.
    pub fn pop_front(&mut self) -> Option<T> {
        let from_kept = match (self.kept.front(), self.droppable.front()) {
            (Some(kept), Some(droppable)) => kept.order < droppable.order,
            (Some(_), None) => true,
            (None, Some(_)) => false,
            (None, None) => return None,
        };
        if from_kept {
            let entry = self.kept.pop_front()?;
            self.bytes -= entry.bytes;
            Some(entry.data)
        } else {
            self.pop_droppable().map(|entry| entry.data)
        }
    }

    /// Drain every queued message in FIFO order into a `Vec`. Used to pull the
    /// whole backlog out under one lock before writing it to the socket.
    pub fn take_all(&mut self) -> Vec<T> {
        self.bytes = 0;
        self.droppable_bytes = 0;
        self.head += self.droppable.len() as u64;
        self.index = None;
        if self.kept.is_empty() {
            return self.droppable.drain(..).map(|e| e.data).collect();
        }
        if self.droppable.is_empty() {
            return self.kept.drain(..).map(|e| e.data).collect();
        }
        let mut out = Vec::with_capacity(self.len());
        let mut kept = self.kept.drain(..).peekable();
        let mut droppable = self.droppable.drain(..).peekable();
        loop {
            let next = match (kept.peek(), droppable.peek()) {
                (Some(k), Some(d)) if k.order < d.order => kept.next(),
                (_, Some(_)) => droppable.next(),
                (Some(_), None) => kept.next(),
                (None, None) => None,
            };
            let Some(entry) = next else { break };
            out.push(entry.data);
        }
        out
    }
}

#[cfg(test)]
#[path = "outbound_tests.rs"]
mod tests;
