//! The run as it goes: open connections per router, and each interval's
//! traffic and latency, written as JSON lines when the scenario asks
//! (`report_every_secs`). A soak reads these over time; a failure test
//! reads when a router's clients left and when they were back.

use std::io::Write;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use serde::Serialize;

use super::{Ctx, Phase};
use crate::stats::{ClientUsage, Shards, Summary};

pub struct Live {
    /// Connections in now, per router.
    open: Vec<AtomicI64>,
    /// Since the last interval line.
    delivered: Vec<AtomicU64>,
    sent: AtomicU64,
    dropped: AtomicU64,
    rejoined: AtomicU64,
    latency: Shards,
    cross: Shards,
    /// Latency of deliveries to connections on each router.
    by_router: Vec<Shards>,
    /// Interval lines are written, so latency is recorded here too.
    reporting: bool,
}

impl Live {
    pub fn new(routers: usize, shards: usize, reporting: bool) -> Self {
        Self {
            open: (0..routers).map(|_| AtomicI64::new(0)).collect(),
            delivered: (0..routers).map(|_| AtomicU64::new(0)).collect(),
            sent: AtomicU64::new(0),
            dropped: AtomicU64::new(0),
            rejoined: AtomicU64::new(0),
            latency: Shards::new(if reporting { shards } else { 1 }),
            cross: Shards::new(if reporting { shards } else { 1 }),
            by_router: (0..routers)
                .map(|_| Shards::new(if reporting { 4 } else { 1 }))
                .collect(),
            reporting,
        }
    }

    /// A connection got in to `router` (first time or back).
    pub fn joined(&self, router: usize, again: bool) {
        self.open[router].fetch_add(1, Ordering::Relaxed);
        if again {
            self.rejoined.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// The router closed a connection.
    pub fn left(&self, router: usize) {
        self.open[router].fetch_sub(1, Ordering::Relaxed);
        self.dropped.fetch_add(1, Ordering::Relaxed);
    }

    pub fn sent(&self) {
        if self.reporting {
            self.sent.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// A delivery to a connection on `router`; `cross` when the publisher
    /// was on another router.
    pub fn delivered(&self, router: usize, task: usize, micros: u64, cross: bool) {
        if !self.reporting {
            return;
        }
        self.delivered[router].fetch_add(1, Ordering::Relaxed);
        self.latency.record(task, micros);
        self.by_router[router].record(task, micros);
        if cross {
            self.cross.record(task, micros);
        }
    }

    pub fn open_now(&self) -> Vec<i64> {
        self.open
            .iter()
            .map(|n| n.load(Ordering::Relaxed))
            .collect()
    }
}

/// One interval.
#[derive(Debug, Serialize)]
struct Line {
    /// Seconds since the run started, at the end of the interval.
    t_secs: f64,
    phase: &'static str,
    /// Connections in at the end of the interval, per router.
    open: Vec<i64>,
    sent: u64,
    /// Deliveries per router of the receiving connection.
    delivered: Vec<u64>,
    latency_us: Summary,
    #[serde(skip_serializing_if = "Option::is_none")]
    cross_router_latency_us: Option<Summary>,
    /// p99 of deliveries to connections on each router (0: none).
    #[serde(skip_serializing_if = "Option::is_none")]
    p99_by_router_us: Option<Vec<u64>>,
    dropped: u64,
    rejoined: u64,
    client_cpu_per_sec: f64,
}

fn phase_name(phase: Phase) -> &'static str {
    match phase {
        Phase::Connecting => "connecting",
        Phase::Run { .. } => "run",
        Phase::Check => "check",
        Phase::Storm => "storm",
        Phase::Close => "close",
    }
}

/// Write a line every `report_every_secs` until aborted; `None` when the
/// scenario asks for none.
pub fn spawn(ctx: &Arc<Ctx>) -> Result<Option<tokio::task::JoinHandle<()>>> {
    let every = ctx.scenario.report_every_secs;
    if every <= 0.0 {
        return Ok(None);
    }
    let mut out: Box<dyn Write + Send> = match &ctx.scenario.intervals_path {
        Some(path) => {
            Box::new(std::fs::File::create(path).with_context(|| format!("creating {path}"))?)
        }
        None => Box::new(std::io::stderr()),
    };
    let ctx = Arc::clone(ctx);
    Ok(Some(tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs_f64(every));
        tick.tick().await;
        let mut cpu = 0.0;
        let mut last = ctx.now_ns();
        loop {
            tick.tick().await;
            let now = ctx.now_ns();
            let live = &ctx.live;
            let usage = ClientUsage::now(1.0);
            let cpu_now = usage.user_cpu_secs + usage.sys_cpu_secs;
            let secs = (now - last) as f64 / 1e9;
            let cross = live.cross.take();
            let line = Line {
                t_secs: (now as f64 / 1e8).round() / 10.0,
                phase: phase_name(*ctx.phase.borrow()),
                open: live.open_now(),
                sent: live.sent.swap(0, Ordering::Relaxed),
                delivered: live
                    .delivered
                    .iter()
                    .map(|n| n.swap(0, Ordering::Relaxed))
                    .collect(),
                latency_us: Summary::of(&live.latency.take()),
                cross_router_latency_us: (live.open.len() > 1).then(|| Summary::of(&cross)),
                p99_by_router_us: (live.open.len() > 1).then(|| {
                    live.by_router
                        .iter()
                        .map(|s| s.take().value_at_quantile(0.99))
                        .collect()
                }),
                dropped: live.dropped.swap(0, Ordering::Relaxed),
                rejoined: live.rejoined.swap(0, Ordering::Relaxed),
                client_cpu_per_sec: ((cpu_now - cpu) / secs.max(f64::EPSILON) * 100.0).round()
                    / 100.0,
            };
            cpu = cpu_now;
            last = now;
            let Ok(text) = serde_json::to_string(&line) else {
                continue;
            };
            if writeln!(out, "{text}").and_then(|()| out.flush()).is_err() {
                return;
            }
        }
    })))
}
