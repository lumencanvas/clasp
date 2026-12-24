//! Tests for the outbound queue.

use super::*;

fn key(s: &str) -> Option<Arc<str>> {
    Some(Arc::from(s))
}

/// The queue's rules written plainly: one list in FIFO order, every
/// lookup a scan.
struct Model {
    /// (data, key, droppable, order)
    items: VecDeque<(u32, Option<Arc<str>>, bool, u64)>,
    capacity: usize,
    next_order: u64,
    barrier: u64,
}

impl Model {
    fn new(capacity: usize) -> Self {
        Self {
            items: VecDeque::new(),
            capacity,
            next_order: 1,
            barrier: 0,
        }
    }

    fn append(&mut self, data: u32, key: Option<Arc<str>>, droppable: bool) {
        self.items
            .push_back((data, key.filter(|_| droppable), droppable, self.next_order));
        self.next_order += 1;
    }

    fn push(&mut self, data: u32, policy: DropPolicy, key: Option<Arc<str>>) -> PushOutcome {
        let droppable = matches!(policy, DropPolicy::Coalesce | DropPolicy::DropOldest);
        if policy == DropPolicy::Coalesce {
            if let Some(k) = &key {
                let barrier = self.barrier;
                if let Some(e) = self
                    .items
                    .iter_mut()
                    .rev()
                    .find(|e| e.2 && e.1.as_ref() == Some(k))
                {
                    if e.3 > barrier {
                        e.0 = data;
                        return PushOutcome::Coalesced;
                    }
                }
            }
        }
        if self.items.len() < self.capacity {
            if policy == DropPolicy::Reliable {
                self.barrier = self.next_order;
            }
            self.append(data, key, droppable);
            return PushOutcome::Queued;
        }
        match policy {
            DropPolicy::DropNewest => PushOutcome::Rejected,
            DropPolicy::Reliable => PushOutcome::WouldBlock,
            _ => {
                // Reliable messages may run past capacity, so making room
                // can take several.
                if self.items.iter().filter(|e| !e.2).count() >= self.capacity {
                    return PushOutcome::Rejected;
                }
                while self.items.len() >= self.capacity {
                    let oldest = self
                        .items
                        .iter()
                        .position(|e| e.2)
                        .expect("a droppable entry");
                    self.items.remove(oldest);
                }
                self.append(data, key, droppable);
                PushOutcome::DroppedOldest
            }
        }
    }

    fn push_reliable(&mut self, data: u32) {
        self.barrier = self.next_order;
        self.append(data, None, false);
    }
}

#[test]
fn the_index_behaves_exactly_like_a_scan() {
    // A small linear congruential generator: the same run every time.
    let mut seed: u64 = 0x2545_f491_4f6c_dd1d;
    let mut next = move |n: u64| {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (seed >> 33) % n
    };
    let keys: Vec<Arc<str>> = (0..60).map(|i| Arc::from(format!("/k/{i}"))).collect();
    for capacity in [8, 40, 200] {
        let mut q: OutboundQueue<u32> = OutboundQueue::new(capacity);
        let mut model = Model::new(capacity);
        for step in 0..50_000u32 {
            match next(20) {
                0..=1 => assert_eq!(q.pop_front(), model.items.pop_front().map(|e| e.0)),
                2 if next(50) == 0 => {
                    let all: Vec<u32> = model.items.drain(..).map(|e| e.0).collect();
                    assert_eq!(q.take_all(), all);
                }
                _ => {
                    let policy = match next(12) {
                        0 => DropPolicy::DropOldest,
                        1 => DropPolicy::DropNewest,
                        2 => DropPolicy::Reliable,
                        3 if next(4) == 0 => {
                            assert!(q.push_reliable(step, usize::MAX));
                            model.push_reliable(step);
                            continue;
                        }
                        _ => DropPolicy::Coalesce,
                    };
                    let key = (next(8) != 0).then(|| Arc::clone(&keys[next(60) as usize]));
                    assert_eq!(
                        q.push(step, policy, key.clone()),
                        model.push(step, policy, key),
                        "capacity {capacity}, step {step}"
                    );
                }
            }
            assert_eq!(q.len(), model.items.len());
        }
        let all: Vec<u32> = model.items.drain(..).map(|e| e.0).collect();
        assert_eq!(q.take_all(), all);
    }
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
        q.push(vec![0; 4], DropPolicy::DropOldest, None),
        PushOutcome::Queued
    );
    assert_eq!(
        q.push(vec![1; 4], DropPolicy::Coalesce, key("/a")),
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

#[test]
fn a_full_queue_evicts_params_and_streams_never_replies_or_events() {
    let mut q: OutboundQueue<i32> = OutboundQueue::new(4);
    assert!(q.push_reliable(1, usize::MAX)); // a SNAPSHOT
    q.push(2, DropPolicy::DropNewest, None); // an event
    q.push(3, DropPolicy::Coalesce, key("/a"));
    q.push(4, DropPolicy::DropOldest, None);
    assert_eq!(
        q.push(5, DropPolicy::DropOldest, None),
        PushOutcome::DroppedOldest
    );
    assert_eq!(
        q.push(6, DropPolicy::Coalesce, key("/b")),
        PushOutcome::DroppedOldest
    );
    assert_eq!(q.take_all(), vec![1, 2, 5, 6]);
}

#[test]
fn a_queue_full_of_replies_and_events_rejects_a_droppable_message() {
    let mut q: OutboundQueue<i32> = OutboundQueue::new(2);
    assert!(q.push_reliable(1, usize::MAX));
    q.push(2, DropPolicy::DropNewest, None);
    assert_eq!(
        q.push(3, DropPolicy::DropOldest, None),
        PushOutcome::Rejected
    );
    assert_eq!(
        q.push(4, DropPolicy::Coalesce, key("/a")),
        PushOutcome::Rejected
    );
    assert_eq!(q.pop_front(), Some(1));
    assert_eq!(q.pop_front(), Some(2));
    assert_eq!(q.pop_front(), None);
}

#[test]
fn bytes_held_by_replies_leave_older_params_queued() {
    let mut q = sized(10);
    q.push(vec![0; 2], DropPolicy::Coalesce, key("/a"));
    assert!(q.push_reliable(vec![1; 7], usize::MAX));
    // Evicting /a would free 2 bytes, not the 4 needed: nothing is evicted.
    assert_eq!(
        q.push(vec![2; 4], DropPolicy::DropOldest, None),
        PushOutcome::Rejected
    );
    assert_eq!(q.len(), 2);
    assert_eq!(q.bytes(), 9);
}

#[test]
fn a_value_is_never_coalesced_ahead_of_a_reliable_message() {
    // SET /a 1 waits, a SNAPSHOT holding /a 2 follows it, then SET /a 3:
    // folding 3 into the first slot would deliver it before the snapshot,
    // leaving the client on 2.
    let mut q: OutboundQueue<i32> = OutboundQueue::new(8);
    q.push(1, DropPolicy::Coalesce, key("/a"));
    assert!(q.push_reliable(2, usize::MAX));
    assert_eq!(
        q.push(3, DropPolicy::Coalesce, key("/a")),
        PushOutcome::Queued
    );
    // Behind the snapshot, values coalesce again.
    assert_eq!(
        q.push(4, DropPolicy::Coalesce, key("/a")),
        PushOutcome::Coalesced
    );
    assert_eq!(q.push(5, DropPolicy::Reliable, None), PushOutcome::Queued);
    assert_eq!(
        q.push(6, DropPolicy::Coalesce, key("/a")),
        PushOutcome::Queued
    );
    assert_eq!(q.take_all(), vec![1, 2, 4, 5, 6]);
}

#[test]
fn an_event_is_never_replaced_by_a_value() {
    let mut q: OutboundQueue<i32> = OutboundQueue::new(8);
    q.push(1, DropPolicy::DropNewest, key("/a"));
    assert_eq!(
        q.push(2, DropPolicy::Coalesce, key("/a")),
        PushOutcome::Queued
    );
    assert_eq!(q.take_all(), vec![1, 2]);
}
