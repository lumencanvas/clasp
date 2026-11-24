//! Duplicate suppression for transports that deliver once per subscription.
//!
//! NATS delivers a message once for every subscription that matches it. A pod
//! holds one subscription per subject its local clients are interested in, and
//! those subjects can overlap: `clasp.a.>` (a client subscribed to `/a/**`)
//! and `clasp.a.b` (another client subscribed to `/a/b`) both match a publish
//! to `clasp.a.b`. The pod then receives the same signal twice, and because
//! inbound delivery re-runs the local subscription trie each time, every
//! matching client would get it twice.
//!
//! The publisher stamps each signal with a sequence number that increases per
//! bus instance, and the receiver asks a [`SignalDeduper`] whether it has
//! already forwarded that `(origin, seq)` pair.
//!
//! A high-water mark per origin would be wrong. The subscriptions of one pod
//! are read independently, so seq 6 on one subscription can be seen before
//! seq 5 on another, and seq 5 may match only the second. Dropping everything
//! at or below the highest seq seen would lose it. The deduper therefore
//! remembers a bounded window of the exact ids it has seen per origin.
//!
//! This type is plain data with no I/O and is part of the default build, so
//! any transport with per-subscription delivery can share it.

use std::collections::{HashMap, HashSet, VecDeque};

/// Default number of recent sequence numbers remembered per origin.
pub const DEFAULT_DEDUP_WINDOW: usize = 4096;

/// Default number of origins tracked at once.
pub const DEFAULT_DEDUP_MAX_ORIGINS: usize = 256;

/// The recent sequence numbers seen from one origin.
#[derive(Debug, Default)]
struct OriginWindow {
    /// Seen ids in arrival order, oldest at the front, for eviction.
    order: VecDeque<u64>,
    /// The same ids, for membership tests.
    seen: HashSet<u64>,
    /// Value of the deduper's clock when this origin was last heard from.
    last_used: u64,
}

/// Remembers which `(origin, seq)` pairs were recently seen so a signal that
/// arrives once per matching subscription is forwarded only once.
///
/// Memory is bounded on both axes: at most `window` ids per origin, and at
/// most `max_origins` origins. When a new origin arrives at the origin limit,
/// the origin heard from least recently is forgotten. Both limits fail open: a
/// duplicate whose first copy has already left the window, or whose origin was
/// forgotten in between, is forwarded again. Nothing distinct is ever dropped
/// because of the limits.
///
/// An origin is a pod id, which is unique per process start. A restarted pod
/// counts its sequence from the beginning again, but it does so under a new
/// pod id, so it is a new origin with an empty window and its low sequence
/// numbers are not mistaken for ones its previous incarnation sent. That is
/// why a pod id must never be reused across restarts.
///
/// The deduper is not internally synchronized. Share one instance between all
/// readers of a bus behind a mutex.
#[derive(Debug)]
pub struct SignalDeduper {
    window: usize,
    max_origins: usize,
    origins: HashMap<String, OriginWindow>,
    /// Logical clock, advanced on every observation, used to find the origin
    /// heard from least recently.
    clock: u64,
}

impl Default for SignalDeduper {
    fn default() -> Self {
        Self::new()
    }
}

impl SignalDeduper {
    /// A deduper with the default limits.
    pub fn new() -> Self {
        Self::with_limits(DEFAULT_DEDUP_WINDOW, DEFAULT_DEDUP_MAX_ORIGINS)
    }

    /// A deduper remembering the last `window` ids for each of at most
    /// `max_origins` origins. Both limits are raised to 1 if given as 0.
    pub fn with_limits(window: usize, max_origins: usize) -> Self {
        Self {
            window: window.max(1),
            max_origins: max_origins.max(1),
            origins: HashMap::new(),
            clock: 0,
        }
    }

    /// Record `(origin, seq)` and report whether this is its first sighting.
    ///
    /// Returns `true` if the signal should be forwarded, and `false` if the
    /// same pair is still in the window, which means a copy was forwarded
    /// already.
    pub fn first_sighting(&mut self, origin: &str, seq: u64) -> bool {
        self.clock += 1;
        let clock = self.clock;

        if !self.origins.contains_key(origin) {
            if self.origins.len() >= self.max_origins {
                self.forget_least_recent_origin();
            }
            self.origins
                .insert(origin.to_string(), OriginWindow::default());
        }
        let window = self.window;
        let entry = self
            .origins
            .get_mut(origin)
            .expect("origin was inserted above");
        entry.last_used = clock;

        if !entry.seen.insert(seq) {
            return false;
        }
        entry.order.push_back(seq);
        if entry.order.len() > window {
            if let Some(oldest) = entry.order.pop_front() {
                entry.seen.remove(&oldest);
            }
        }
        true
    }

    /// Number of origins currently tracked.
    pub fn tracked_origins(&self) -> usize {
        self.origins.len()
    }

    /// Drop the origin heard from least recently. A linear scan, but it runs
    /// only when a new origin appears at the limit, and the limit is small.
    fn forget_least_recent_origin(&mut self) {
        let oldest = self
            .origins
            .iter()
            .min_by_key(|(_, w)| w.last_used)
            .map(|(origin, _)| origin.clone());
        if let Some(origin) = oldest {
            self.origins.remove(&origin);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_is_dropped() {
        let mut d = SignalDeduper::new();
        assert!(d.first_sighting("pod-a", 1));
        assert!(!d.first_sighting("pod-a", 1), "second copy is a duplicate");
        assert!(!d.first_sighting("pod-a", 1), "and so is a third");
        assert!(d.first_sighting("pod-a", 2));
    }

    #[test]
    fn same_seq_from_different_origins_is_distinct() {
        let mut d = SignalDeduper::new();
        assert!(d.first_sighting("pod-a", 1));
        assert!(d.first_sighting("pod-b", 1));
        assert!(!d.first_sighting("pod-a", 1));
        assert!(!d.first_sighting("pod-b", 1));
    }

    /// The case a high-water mark gets wrong: two subscriptions are read
    /// independently, so a later seq can be seen first, and the earlier one
    /// may have matched only the slower subscription.
    #[test]
    fn out_of_order_distinct_ids_are_kept() {
        let mut d = SignalDeduper::new();
        assert!(d.first_sighting("pod-a", 6));
        assert!(
            d.first_sighting("pod-a", 5),
            "an earlier seq arriving late is not a duplicate"
        );
        assert!(d.first_sighting("pod-a", 3));
        assert!(d.first_sighting("pod-a", 7));
        // Their second copies, in yet another order, are all duplicates.
        for seq in [5, 7, 3, 6] {
            assert!(!d.first_sighting("pod-a", seq), "seq {seq} seen twice");
        }
    }

    /// Two subscriptions each delivering the full stream, interleaved in
    /// blocks so one reader runs well ahead of the other.
    #[test]
    fn interleaved_overlapping_streams_forward_each_id_once() {
        let mut d = SignalDeduper::with_limits(64, 4);
        let mut forwarded = Vec::new();
        for block in 0..10u64 {
            let range = (block * 20 + 1)..=(block * 20 + 20);
            // Reader one sees the block, then reader two sees the same block.
            for seq in range.clone().chain(range) {
                if d.first_sighting("pod-a", seq) {
                    forwarded.push(seq);
                }
            }
        }
        assert_eq!(forwarded, (1..=200).collect::<Vec<u64>>());
    }

    #[test]
    fn window_evicts_the_oldest_ids_only() {
        let mut d = SignalDeduper::with_limits(4, 8);
        for seq in 1..=4 {
            assert!(d.first_sighting("pod-a", seq));
        }
        // Window is full of 1..=4; all are still remembered.
        for seq in 1..=4 {
            assert!(!d.first_sighting("pod-a", seq));
        }
        // 5 pushes out 1, the oldest.
        assert!(d.first_sighting("pod-a", 5));
        for seq in 2..=5 {
            assert!(
                !d.first_sighting("pod-a", seq),
                "seq {seq} is in the window"
            );
        }
        // 1 has left the window, so it fails open and is forwarded again. That
        // re-admits 1 and pushes out 2.
        assert!(d.first_sighting("pod-a", 1));
        assert!(d.first_sighting("pod-a", 2));
    }

    #[test]
    fn window_memory_stays_bounded() {
        let mut d = SignalDeduper::with_limits(16, 2);
        for seq in 0..10_000u64 {
            assert!(d.first_sighting("pod-a", seq));
        }
        let w = &d.origins["pod-a"];
        assert_eq!(w.order.len(), 16);
        assert_eq!(w.seen.len(), 16);
        // Exactly the most recent 16 are remembered.
        assert!(!d.first_sighting("pod-a", 9_999));
        assert!(!d.first_sighting("pod-a", 9_984));
        assert!(d.first_sighting("pod-a", 9_983));
    }

    #[test]
    fn rejected_duplicates_do_not_consume_the_window() {
        let mut d = SignalDeduper::with_limits(2, 2);
        assert!(d.first_sighting("pod-a", 1));
        assert!(d.first_sighting("pod-a", 2));
        for _ in 0..100 {
            assert!(!d.first_sighting("pod-a", 2));
        }
        assert!(
            !d.first_sighting("pod-a", 1),
            "1 was not pushed out by repeats"
        );
    }

    #[test]
    fn number_of_origins_is_bounded() {
        let mut d = SignalDeduper::with_limits(8, 3);
        for i in 0..1_000 {
            assert!(d.first_sighting(&format!("pod-{i}"), 1));
            assert!(d.tracked_origins() <= 3);
        }
        assert_eq!(d.tracked_origins(), 3);
    }

    #[test]
    fn origin_eviction_forgets_the_least_recently_heard() {
        let mut d = SignalDeduper::with_limits(8, 2);
        assert!(d.first_sighting("pod-a", 1));
        assert!(d.first_sighting("pod-b", 1));
        // Hearing from pod-a again makes pod-b the least recent.
        assert!(!d.first_sighting("pod-a", 1));
        assert!(d.first_sighting("pod-c", 1));
        assert_eq!(d.tracked_origins(), 2);
        assert!(!d.first_sighting("pod-a", 1), "pod-a was kept");
        assert!(!d.first_sighting("pod-c", 1), "pod-c was kept");
        // pod-b was forgotten, so its id fails open and is forwarded again.
        assert!(d.first_sighting("pod-b", 1));
    }

    /// A restarted pod counts from the beginning again. It has a new pod id,
    /// so it is a new origin and nothing it sends is taken for a repeat of
    /// what the previous incarnation sent.
    #[test]
    fn restarted_origin_with_restarted_seq_is_not_dropped() {
        let mut d = SignalDeduper::new();
        for seq in 1..=50 {
            assert!(d.first_sighting("pod-a-incarnation-1", seq));
        }
        for seq in 1..=50 {
            assert!(
                d.first_sighting("pod-a-incarnation-2", seq),
                "seq {seq} from the restarted pod was wrongly dropped"
            );
        }
        // Each incarnation is still deduplicated on its own.
        assert!(!d.first_sighting("pod-a-incarnation-1", 50));
        assert!(!d.first_sighting("pod-a-incarnation-2", 50));
    }

    #[test]
    fn zero_limits_are_raised_to_one() {
        let mut d = SignalDeduper::with_limits(0, 0);
        assert!(d.first_sighting("pod-a", 1));
        assert!(!d.first_sighting("pod-a", 1));
        assert!(d.first_sighting("pod-b", 1));
        assert_eq!(d.tracked_origins(), 1);
    }

    #[test]
    fn extreme_sequence_values_are_plain_ids() {
        let mut d = SignalDeduper::new();
        assert!(d.first_sighting("pod-a", u64::MAX));
        assert!(d.first_sighting("pod-a", 0));
        assert!(!d.first_sighting("pod-a", u64::MAX));
        assert!(!d.first_sighting("pod-a", 0));
    }
}
