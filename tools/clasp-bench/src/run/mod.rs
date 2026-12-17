//! Running a scenario: open the connections at the configured rate, move
//! every task through the phases, collect what they report.

mod live;
mod reconnect;
mod roles;
mod task;

use std::collections::BTreeMap;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use tokio::sync::{mpsc, watch};

use crate::conn::{self, Target, Ws};
use crate::report::{self, Report};
use crate::sampler::{self, RelaySampler};
use crate::scenario::{Kind, Scenario};
use crate::stats::Shards;
pub use roles::Role;
pub use task::TaskResult;

/// Where the run is. Tasks watch it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Phase {
    Connecting,
    /// Traffic: counted from `from_ns`, publishers stop at `stop_ns`.
    Run {
        from_ns: u64,
        stop_ns: u64,
    },
    /// Idle: each connection checks it is still in.
    Check,
    /// Reconnect storm: every connection drops and reconnects now.
    Storm,
    Close,
}

/// What every connection task shares.
pub struct Ctx {
    pub scenario: Scenario,
    /// The routers, in the scenario's order.
    targets: Vec<Target>,
    local: Vec<IpAddr>,
    clock: Instant,
    pub phase: watch::Receiver<Phase>,
    /// Delivery latency; for idle the PING round trip, for a storm the
    /// reconnect time.
    pub latency: Shards,
    /// Delivery latency from a publisher on another router.
    pub cross_latency: Shards,
    /// Rejoin: from the router closing a connection to getting back in.
    pub rejoin_latency: Shards,
    /// Open connections per router and per-interval counts.
    pub live: live::Live,
    /// How late publishers sent, against their schedule.
    pub send_lag: Shards,
    pub connect_latency: Shards,
    /// The measured window, set once before the traffic starts.
    window: std::sync::OnceLock<(u64, u64)>,
    /// This run's id, in every stamp it sends.
    pub run: u32,
}

impl Ctx {
    pub fn now_ns(&self) -> u64 {
        self.clock.elapsed().as_nanos() as u64
    }

    pub fn instant_at(&self, ns: u64) -> tokio::time::Instant {
        tokio::time::Instant::from_std(self.clock + Duration::from_nanos(ns))
    }

    /// How many routers connections are spread over.
    pub fn routers(&self) -> usize {
        self.targets.len()
    }

    pub fn closing(&self) -> bool {
        *self.phase.borrow() == Phase::Close
    }

    pub fn connect_timeout(&self) -> Duration {
        Duration::from_secs_f64(self.scenario.connect_timeout_secs)
    }

    /// Whether a message sent at `ns` falls in the measured window.
    pub fn in_window(&self, ns: u64) -> bool {
        self.window
            .get()
            .is_some_and(|&(from, stop)| ns >= from && ns < stop)
    }

    pub async fn wait_for(&self, wanted: Phase) {
        let mut phase = self.phase.clone();
        let _ = phase.wait_for(|p| *p == wanted).await;
    }

    pub async fn wait_for_run(&self) -> (u64, u64) {
        let mut phase = self.phase.clone();
        let run = phase
            .wait_for(|p| matches!(p, Phase::Run { .. }))
            .await
            .map(|p| *p);
        match run {
            Ok(Phase::Run { from_ns, stop_ns }) => (from_ns, stop_ns),
            _ => (0, 0),
        }
    }

    /// Connect to `router` and complete the handshake; the first connect
    /// of each client is recorded, a reconnect is not.
    pub async fn connect(&self, index: usize, router: usize, first: bool) -> Result<Ws> {
        let local = (!self.local.is_empty()).then(|| self.local[index % self.local.len()]);
        let started = Instant::now();
        let hello = conn::Hello {
            token: self.scenario.token.as_deref(),
            name: format!("bench-{index}"),
            acks: self.scenario.acks,
            features: &[],
        };
        let ws = conn::connect(&self.targets[router], local, hello, self.connect_timeout()).await?;
        if first {
            self.connect_latency
                .record(index, started.elapsed().as_micros() as u64);
        }
        Ok(ws)
    }
}

/// Open `roles` at the scenario's connect rate; the handles in order.
fn ramp(
    ctx: &Arc<Ctx>,
    roles: Vec<Role>,
    ready: &mpsc::UnboundedSender<Result<(), String>>,
) -> tokio::task::JoinHandle<Vec<tokio::task::JoinHandle<TaskResult>>> {
    let ctx = Arc::clone(ctx);
    let ready = ready.clone();
    tokio::spawn(async move {
        let step = Duration::from_millis(10);
        let per_step = ctx.scenario.connect_rate * step.as_secs_f64();
        let mut handles = Vec::with_capacity(roles.len());
        let mut owed = 0.0;
        let mut tick = tokio::time::interval(step);
        let mut roles = roles.into_iter().enumerate();
        'ramp: loop {
            tick.tick().await;
            owed += per_step;
            while owed >= 1.0 {
                owed -= 1.0;
                let Some((index, role)) = roles.next() else {
                    break 'ramp;
                };
                let ctx = Arc::clone(&ctx);
                let ready = ready.clone();
                handles.push(tokio::spawn(task::run(ctx, index, role, ready)));
            }
        }
        handles
    })
}

/// Wait for `count` outcomes on `ready`, or until `deadline`.
async fn gather(
    ready: &mut mpsc::UnboundedReceiver<Result<(), String>>,
    count: usize,
    deadline: Duration,
) -> (u64, BTreeMap<String, u64>) {
    let mut ok = 0;
    let mut failures = BTreeMap::new();
    let _ = tokio::time::timeout(deadline, async {
        for _ in 0..count {
            match ready.recv().await {
                Some(Ok(())) => ok += 1,
                Some(Err(kind)) => *failures.entry(kind).or_insert(0) += 1,
                None => break,
            }
        }
    })
    .await;
    let missing = count as u64 - ok - failures.values().sum::<u64>();
    if missing > 0 {
        *failures.entry("no_answer".to_string()).or_insert(0) += missing;
    }
    (ok, failures)
}

pub async fn run(scenario: Scenario) -> Result<Report> {
    scenario.check()?;
    let mut targets = Vec::new();
    for url in scenario.router_urls() {
        targets.push(Target::resolve(url, scenario.tls_accept_invalid_certs).await?);
    }
    let local = scenario
        .local_addrs
        .iter()
        .map(|a| a.parse().with_context(|| format!("local address {a}")))
        .collect::<Result<Vec<IpAddr>>>()?;
    let started_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let (phase_tx, phase_rx) = watch::channel(Phase::Connecting);
    let shards = 4 * std::thread::available_parallelism().map_or(4, |n| n.get());
    let ctx = Arc::new(Ctx {
        scenario: scenario.clone(),
        live: live::Live::new(targets.len(), shards, scenario.report_every_secs > 0.0),
        targets,
        local,
        clock: Instant::now(),
        phase: phase_rx,
        latency: Shards::new(shards),
        cross_latency: Shards::new(shards),
        rejoin_latency: Shards::new(shards),
        send_lag: Shards::new(shards),
        connect_latency: Shards::new(shards),
        window: std::sync::OnceLock::new(),
        run: run_id(),
    });
    let intervals = live::spawn(&ctx)?;
    let sampler = scenario.relay_pid.map(RelaySampler::start);
    let before_kb = match scenario.relay_pid {
        Some(pid) => sampler::rss_kb(pid).await.unwrap_or(0),
        None => 0,
    };

    let roles = roles::roles(&scenario);
    let total = roles.len();
    let role_list = roles.clone();
    let (ready_tx, mut ready_rx) = mpsc::unbounded_channel();
    let ramping = ramp(&ctx, roles, &ready_tx);
    let ramp_secs = total as f64 / scenario.connect_rate;
    let deadline = Duration::from_secs_f64(ramp_secs + scenario.connect_timeout_secs + 5.0);
    let (open, connect_failures) = gather(&mut ready_rx, total, deadline).await;
    let connected_kb = match scenario.relay_pid {
        Some(pid) => sampler::rss_kb(pid).await.unwrap_or(0),
        None => 0,
    };

    let mut storm = None;
    match scenario.kind {
        Kind::Idle => {
            tokio::time::sleep(Duration::from_secs_f64(scenario.duration_secs)).await;
            let _ = phase_tx.send(Phase::Check);
            gather(&mut ready_rx, open as usize, Duration::from_secs(6)).await;
        }
        Kind::ReconnectStorm => {
            tokio::time::sleep(Duration::from_secs(1)).await;
            let started = Instant::now();
            let _ = phase_tx.send(Phase::Storm);
            let wait = Duration::from_secs_f64(scenario.connect_timeout_secs + 5.0);
            let (back, failures) = gather(&mut ready_rx, open as usize, wait).await;
            storm = Some((back, failures, started.elapsed().as_secs_f64()));
        }
        Kind::Fanout | Kind::Fanin | Kind::Rooms => {
            let from_ns = ctx.now_ns() + (scenario.warmup_secs * 1e9) as u64;
            let stop_ns = from_ns + (scenario.duration_secs * 1e9) as u64;
            let _ = ctx.window.set((from_ns, stop_ns));
            let _ = phase_tx.send(Phase::Run { from_ns, stop_ns });
            tokio::time::sleep_until(ctx.instant_at(stop_ns)).await;
            tokio::time::sleep(Duration::from_secs_f64(scenario.drain_secs)).await;
        }
    }
    let end_kb = match scenario.relay_pid {
        Some(pid) => sampler::rss_kb(pid).await.unwrap_or(0),
        None => 0,
    };
    let _ = phase_tx.send(Phase::Close);

    let mut results = Vec::with_capacity(total);
    for handle in ramping.await? {
        results.push(handle.await.unwrap_or_default());
    }
    if let Some(intervals) = intervals {
        intervals.abort();
    }
    let elapsed = ctx.clock.elapsed().as_secs_f64();
    let relay = sampler.map(|s| s.finish(before_kb, connected_kb, end_kb, open));
    Ok(report::build(report::Inputs {
        scenario,
        started_unix,
        elapsed_secs: elapsed,
        ctx: &ctx,
        roles: &role_list,
        results: &results,
        connect_failures,
        storm,
        relay,
    }))
}

/// An id for this run: the low bits of the time it started, in nanoseconds,
/// mixed with the process id, so two runs started together differ too.
fn run_id() -> u32 {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    (nanos as u32) ^ std::process::id().rotate_left(16)
}
