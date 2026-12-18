//! Histograms shared by many connection tasks, per-subscriber sequence
//! checks, and their JSON summaries.

use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;

use hdrhistogram::Histogram;
use serde::Serialize;

use crate::payload::Stamp;

/// Microseconds, 1 us to 100 s, 3 significant figures.
pub fn histogram() -> Histogram<u64> {
    Histogram::new_with_bounds(1, 100_000_000, 3).expect("valid histogram bounds")
}

/// One histogram split into shards, so thousands of tasks can record into
/// it without one lock. A task records into the shard of its index.
pub struct Shards {
    shards: Vec<Mutex<Histogram<u64>>>,
}

impl Shards {
    pub fn new(count: usize) -> Self {
        Self {
            shards: (0..count.max(1)).map(|_| Mutex::new(histogram())).collect(),
        }
    }

    pub fn record(&self, task: usize, micros: u64) {
        let shard = &self.shards[task % self.shards.len()];
        let mut h = shard.lock().unwrap_or_else(|p| p.into_inner());
        h.saturating_record(micros.max(1));
    }

    pub fn merged(&self) -> Histogram<u64> {
        let mut all = histogram();
        for shard in &self.shards {
            let h = shard.lock().unwrap_or_else(|p| p.into_inner());
            all.add(&*h).expect("same bounds");
        }
        all
    }

    /// Everything recorded since the last call, leaving the shards empty.
    pub fn take(&self) -> Histogram<u64> {
        let mut all = histogram();
        for shard in &self.shards {
            let mut h = shard.lock().unwrap_or_else(|p| p.into_inner());
            all.add(&*h).expect("same bounds");
            h.reset();
        }
        all
    }
}

/// Percentiles of a histogram, in microseconds.
#[derive(Debug, Clone, Serialize)]
pub struct Summary {
    pub count: u64,
    pub mean: f64,
    pub p50: u64,
    pub p90: u64,
    pub p99: u64,
    pub p999: u64,
    pub max: u64,
}

impl Summary {
    pub fn of(h: &Histogram<u64>) -> Self {
        Self {
            count: h.len(),
            mean: (h.mean() * 10.0).round() / 10.0,
            p50: h.value_at_quantile(0.50),
            p90: h.value_at_quantile(0.90),
            p99: h.value_at_quantile(0.99),
            p999: h.value_at_quantile(0.999),
            max: h.max(),
        }
    }
}

/// What one subscriber saw, per publisher: deliveries in the measured
/// window, gaps between consecutive sequence numbers and messages that
/// arrived after a later one.
#[derive(Debug, Default)]
pub struct Sequence {
    last: HashMap<u32, u64>,
    pub delivered: u64,
    pub gaps: u64,
    /// Arrived after a later one from the same publisher.
    pub reordered: u64,
    /// The same message again (the sequence number last seen).
    pub repeated: u64,
    /// Of `repeated`: from a publisher on another router.
    pub repeated_cross: u64,
    /// Of `repeated`: the most microseconds since it was sent.
    pub repeat_age_max_us: u64,
    /// Sent by an earlier run (a value the router kept); not counted.
    pub from_earlier_runs: u64,
}

impl Sequence {
    /// Note `stamp`; `counted` says whether it was sent in the measured
    /// window. Gaps and reorders are checked on every message.
    /// `age_us` is how long ago it was sent, `cross` whether its publisher
    /// was on another router.
    pub fn note(&mut self, stamp: Stamp, counted: bool, cross: bool, age_us: u64) {
        let last = self.last.get(&stamp.publisher).copied();
        // A repeat is counted apart, not as a delivery, so the delivery
        // ratio stays at most 1.
        if last == Some(stamp.seq) {
            self.repeated += 1;
            self.repeated_cross += u64::from(cross);
            self.repeat_age_max_us = self.repeat_age_max_us.max(age_us);
            return;
        }
        if counted {
            self.delivered += 1;
        }
        match last {
            Some(last) if stamp.seq < last => self.reordered += 1,
            Some(last) => {
                self.gaps += stamp.seq - last - 1;
                self.last.insert(stamp.publisher, stamp.seq);
            }
            None => {
                self.last.insert(stamp.publisher, stamp.seq);
            }
        }
    }

    /// Start over after a reconnect: what was missed while out is not
    /// counted as gaps, and a value the router sends again on the new
    /// subscription is not counted as reordered.
    pub fn forget(&mut self) {
        self.last.clear();
    }

    pub fn add(&mut self, other: &Sequence) {
        self.delivered += other.delivered;
        self.gaps += other.gaps;
        self.reordered += other.reordered;
        self.repeated += other.repeated;
        self.repeated_cross += other.repeated_cross;
        self.repeat_age_max_us = self.repeat_age_max_us.max(other.repeat_age_max_us);
        self.from_earlier_runs += other.from_earlier_runs;
    }
}

/// Connection attempts: how long the successful ones took and why the
/// others failed.
#[derive(Debug, Clone, Serialize)]
pub struct Connects {
    pub attempted: u64,
    pub ok: u64,
    pub failed: u64,
    pub failures: BTreeMap<String, u64>,
    pub latency_us: Summary,
}

impl Connects {
    pub fn new(latency: &Histogram<u64>, failures: BTreeMap<String, u64>) -> Self {
        let failed = failures.values().sum::<u64>();
        Self {
            attempted: latency.len() + failed,
            ok: latency.len(),
            failed,
            failures,
            latency_us: Summary::of(latency),
        }
    }
}

/// CPU this process has used, and its peak memory.
#[derive(Debug, Clone, Serialize)]
pub struct ClientUsage {
    pub user_cpu_secs: f64,
    pub sys_cpu_secs: f64,
    /// CPU seconds per elapsed second: near the core count means the load
    /// generator, not the router, may be the limit.
    pub cpu_per_sec: f64,
    pub max_rss_kb: u64,
}

impl ClientUsage {
    /// Not measured on Windows (no `getrusage`): all zero there.
    #[cfg(not(unix))]
    pub fn now(_elapsed_secs: f64) -> Self {
        Self {
            user_cpu_secs: 0.0,
            sys_cpu_secs: 0.0,
            cpu_per_sec: 0.0,
            max_rss_kb: 0,
        }
    }

    #[cfg(unix)]
    pub fn now(elapsed_secs: f64) -> Self {
        // SAFETY: getrusage writes into the struct it is given.
        let usage = unsafe {
            let mut usage: libc::rusage = std::mem::zeroed();
            libc::getrusage(libc::RUSAGE_SELF, &mut usage);
            usage
        };
        let secs = |t: libc::timeval| t.tv_sec as f64 + t.tv_usec as f64 / 1e6;
        let (user, sys) = (secs(usage.ru_utime), secs(usage.ru_stime));
        // Bytes on macOS, kilobytes elsewhere.
        let max_rss_kb = if cfg!(target_os = "macos") {
            usage.ru_maxrss as u64 / 1024
        } else {
            usage.ru_maxrss as u64
        };
        Self {
            user_cpu_secs: user,
            sys_cpu_secs: sys,
            cpu_per_sec: if elapsed_secs > 0.0 {
                (user + sys) / elapsed_secs
            } else {
                0.0
            },
            max_rss_kb,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stamp(publisher: u32, seq: u64) -> Stamp {
        Stamp {
            publisher,
            seq,
            sent_ns: 0,
            router: 0,
            run: 0,
        }
    }

    #[test]
    fn gaps_and_reorders_are_counted_per_publisher() {
        let mut s = Sequence::default();
        for (p, q) in [(1, 0), (1, 1), (2, 5), (1, 4), (2, 6), (1, 3), (1, 5)] {
            s.note(stamp(p, q), true, false, 0);
        }
        // Publisher 1: 0, 1, 4 (gap of 2), 3 (late), 5.
        assert_eq!(s.gaps, 2);
        assert_eq!(s.reordered, 1);
        assert_eq!(s.repeated, 0);
        assert_eq!(s.delivered, 7);
        // Publisher 2's 6 again, from another router, 40 us after sending.
        s.note(stamp(2, 6), false, true, 40);
        s.note(stamp(2, 6), false, false, 7);
        assert_eq!((s.repeated, s.repeated_cross), (2, 1));
        s.note(stamp(2, 6), true, false, 1);
        assert_eq!(s.delivered, 7, "a repeat is not a delivery");
        assert_eq!(s.repeat_age_max_us, 40);
        assert_eq!(s.reordered, 1);
    }

    #[test]
    fn shards_merge_into_one_histogram() {
        let shards = Shards::new(4);
        for task in 0..100 {
            shards.record(task, 10 * task as u64 + 1);
        }
        let all = shards.merged();
        assert_eq!(all.len(), 100);
        assert_eq!(Summary::of(&all).max, all.max());
        assert_eq!(shards.take().len(), 100);
        assert_eq!(shards.take().len(), 0);
        assert_eq!(shards.merged().len(), 0);
    }
}
