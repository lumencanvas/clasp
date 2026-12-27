//! What the router did over the last hour, day and week, for the Overview.
//!
//! Every five seconds the sampler reads each session's frame counters and
//! drop count and keeps the difference from the last reading, so a rate
//! needs no counter on the router's delivery path. A session that closes
//! between two readings loses at most its last five seconds; that is fine
//! for a picture of the whole. Samples live in memory: a restart starts the
//! history again, and the page says since when it has one.
//!
//! Three rings: every sample for an hour, one per minute for a day, one per
//! ten minutes for a week.

use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, Weak};
use std::time::Duration;

use clasp_router::RouterAdmin;
use serde::Serialize;

pub(crate) const SAMPLE_EVERY: Duration = Duration::from_secs(5);

/// One point of history. Rates are per second over the time the point
/// covers; counts are the most at any moment in it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub(crate) struct Sample {
    /// Seconds since the Unix epoch, at the end of what it covers.
    pub at: u64,
    /// Seconds it covers.
    pub span: u64,
    pub sessions: usize,
    pub subscriptions: usize,
    pub params: usize,
    /// Frames clients sent the router, a second.
    pub frames_in: f64,
    /// Frames the router sent clients, a second.
    pub frames_out: f64,
    /// Messages dropped for clients that fell behind, in all.
    pub dropped: u64,
    /// The longest send queue of any client, in messages.
    pub queue_max: usize,
    /// CPU this process used, in percent of one core.
    pub cpu: f64,
    /// This process's resident memory in bytes, 0 when unknown.
    pub rss: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Window {
    Hour,
    Day,
    Week,
}

impl Window {
    pub(crate) fn parse(text: &str) -> Option<Self> {
        match text {
            "1h" => Some(Self::Hour),
            "24h" => Some(Self::Day),
            "7d" => Some(Self::Week),
            _ => None,
        }
    }

    /// How long it covers.
    pub(crate) fn seconds(self) -> u64 {
        match self {
            Self::Hour => 3600,
            Self::Day => 86_400,
            Self::Week => 604_800,
        }
    }
}

struct Ring {
    every: u64,
    keep: usize,
    samples: VecDeque<Sample>,
    /// Finer samples not yet folded into one of this ring's.
    pending: Vec<Sample>,
}

impl Ring {
    fn new(every: u64, keep: usize) -> Self {
        Self {
            every,
            keep,
            samples: VecDeque::new(),
            pending: Vec::new(),
        }
    }

    fn push(&mut self, sample: Sample) {
        if self.samples.len() == self.keep {
            self.samples.pop_front();
        }
        self.samples.push_back(sample);
    }

    /// Fold `sample` in; once the finer samples cover this ring's step,
    /// they become one sample here.
    fn fold(&mut self, sample: Sample) {
        self.pending.push(sample);
        let covered: u64 = self.pending.iter().map(|s| s.span).sum();
        if covered >= self.every {
            let merged = merge(&self.pending);
            self.pending.clear();
            self.push(merged);
        }
    }
}

/// One sample for the time `parts` cover together.
fn merge(parts: &[Sample]) -> Sample {
    let span: u64 = parts.iter().map(|s| s.span).sum();
    let weighted = |f: fn(&Sample) -> f64| {
        if span == 0 {
            0.0
        } else {
            parts.iter().map(|s| f(s) * s.span as f64).sum::<f64>() / span as f64
        }
    };
    Sample {
        at: parts.last().map(|s| s.at).unwrap_or(0),
        span,
        sessions: parts.iter().map(|s| s.sessions).max().unwrap_or(0),
        subscriptions: parts.iter().map(|s| s.subscriptions).max().unwrap_or(0),
        params: parts.iter().map(|s| s.params).max().unwrap_or(0),
        frames_in: weighted(|s| s.frames_in),
        frames_out: weighted(|s| s.frames_out),
        dropped: parts.iter().map(|s| s.dropped).sum(),
        queue_max: parts.iter().map(|s| s.queue_max).max().unwrap_or(0),
        cpu: weighted(|s| s.cpu),
        rss: parts.iter().map(|s| s.rss).max().unwrap_or(0),
    }
}

pub(crate) struct History {
    started: u64,
    rings: Mutex<[Ring; 3]>,
    /// Each live session's counters at the last reading: in, out, dropped.
    last: Mutex<HashMap<String, (u64, u64, u64)>>,
    /// CPU time at the last reading.
    cpu_before: Mutex<Option<Duration>>,
}

impl Default for History {
    fn default() -> Self {
        Self {
            started: crate::files::now(),
            rings: Mutex::new([
                Ring::new(SAMPLE_EVERY.as_secs(), 720),
                Ring::new(60, 1440),
                Ring::new(600, 1008),
            ]),
            last: Mutex::new(HashMap::new()),
            cpu_before: Mutex::new(None),
        }
    }
}

impl History {
    /// When sampling began, in seconds since the Unix epoch.
    pub(crate) fn since(&self) -> u64 {
        self.started
    }

    pub(crate) fn window(&self, window: Window) -> Vec<Sample> {
        let rings = self.rings.lock().unwrap();
        let ring = match window {
            Window::Hour => &rings[0],
            Window::Day => &rings[1],
            Window::Week => &rings[2],
        };
        ring.samples.iter().copied().collect()
    }

    /// The newest five-second sample, if there is one.
    pub(crate) fn latest(&self) -> Option<Sample> {
        self.rings.lock().unwrap()[0].samples.back().copied()
    }

    pub(crate) fn record(&self, sample: Sample) {
        let mut rings = self.rings.lock().unwrap();
        rings[0].push(sample);
        rings[1].fold(sample);
        let minute = rings[1].samples.back().copied();
        // The ten-minute ring folds whole minutes, once each.
        if rings[1].pending.is_empty() {
            if let Some(minute) = minute {
                rings[2].fold(minute);
            }
        }
    }

    /// Read the router and make one sample covering `span` seconds.
    pub(crate) fn read(&self, router: &RouterAdmin, at: u64, span: u64) -> Sample {
        let stats = router.stats();
        let mut last = self.last.lock().unwrap();
        let mut now = HashMap::with_capacity(last.len());
        let (mut got, mut sent, mut dropped, mut queue_max) = (0u64, 0u64, 0u64, 0usize);
        for session in router.sessions() {
            if session.internal {
                continue;
            }
            let counts = (session.frames_in, session.frames_out, session.dropped);
            let before = last.get(&session.id).copied().unwrap_or_default();
            got += counts.0.saturating_sub(before.0);
            sent += counts.1.saturating_sub(before.1);
            dropped += counts.2.saturating_sub(before.2);
            queue_max = queue_max.max(session.queued.map(|q| q.0).unwrap_or(0));
            now.insert(session.id, counts);
        }
        *last = now;
        let per_second = |n: u64| {
            if span == 0 {
                0.0
            } else {
                n as f64 / span as f64
            }
        };
        let cpu_now = crate::process::cpu_time();
        let mut cpu_before = self.cpu_before.lock().unwrap();
        let cpu = match (*cpu_before, cpu_now) {
            (Some(before), Some(now)) if span > 0 => {
                now.saturating_sub(before).as_secs_f64() * 100.0 / span as f64
            }
            _ => 0.0,
        };
        *cpu_before = cpu_now;
        Sample {
            at,
            span,
            sessions: stats.sessions,
            subscriptions: stats.subscriptions,
            params: stats.params,
            frames_in: per_second(got),
            frames_out: per_second(sent),
            dropped,
            queue_max,
            cpu,
            rss: crate::process::resident_bytes().unwrap_or(0),
        }
    }
}

/// Sample the router until the console is dropped.
pub(crate) fn spawn(state: Weak<crate::State>) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(SAMPLE_EVERY);
        // The first reading only sets the baseline.
        let mut primed = false;
        loop {
            tick.tick().await;
            let Some(state) = state.upgrade() else { return };
            let now = crate::files::now();
            let sample = state
                .history
                .read(&state.router, now, SAMPLE_EVERY.as_secs());
            state.refused.read(&state.router.refusals(), now);
            if primed {
                state.history.record(sample);
            }
            primed = true;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(at: u64, out: f64, dropped: u64) -> Sample {
        Sample {
            at,
            span: 5,
            sessions: 2,
            frames_out: out,
            dropped,
            ..Default::default()
        }
    }

    #[test]
    fn minutes_average_rates_and_add_drops() {
        let history = History::default();
        for i in 0..12 {
            history.record(sample(5 * (i + 1), if i < 6 { 10.0 } else { 20.0 }, 1));
        }
        let minutes = history.window(Window::Day);
        assert_eq!(minutes.len(), 1);
        assert_eq!(minutes[0].span, 60);
        assert!((minutes[0].frames_out - 15.0).abs() < 1e-9);
        assert_eq!(minutes[0].dropped, 12);
        assert_eq!(history.window(Window::Hour).len(), 12);
    }

    #[test]
    fn ten_minutes_fold_whole_minutes_once() {
        let history = History::default();
        for i in 0..(12 * 10) {
            history.record(sample(5 * (i + 1), 1.0, 0));
        }
        assert_eq!(history.window(Window::Day).len(), 10);
        let week = history.window(Window::Week);
        assert_eq!(week.len(), 1);
        assert_eq!(week[0].span, 600);
    }

    #[test]
    fn the_hour_keeps_its_last_720_samples() {
        let history = History::default();
        for i in 0..800 {
            history.record(sample(5 * (i + 1), 1.0, 0));
        }
        let hour = history.window(Window::Hour);
        assert_eq!(hour.len(), 720);
        assert_eq!(hour[0].at, 5 * 81);
    }

    #[test]
    fn windows_are_named_as_the_page_asks() {
        assert_eq!(Window::parse("1h"), Some(Window::Hour));
        assert_eq!(Window::parse("7d"), Some(Window::Week));
        assert_eq!(Window::parse("1y"), None);
    }
}
