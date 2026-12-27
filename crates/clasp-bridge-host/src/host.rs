//! Running a set of bridges: start each, start it again with a growing
//! wait when it fails, stop it, and say how each is doing.

use crate::activity::{now_ms, Activity};
use crate::error::HostError;
use crate::forward::{forward_with, Forwarding};
use crate::hosted::HostedBridge;
use crate::status::{BridgeStatus, Phase};
use clasp_bridge::Bridge;
use clasp_client::Clasp;
use futures::future::BoxFuture;
use parking_lot::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tracing::{info, warn};

/// Who a bridge's router client is for.
#[derive(Clone, Debug)]
pub struct Identity {
    pub id: String,
    /// The bridge's address space, such as `/osc`.
    pub namespace: String,
}

/// Connects a router client for a bridge.
pub type Connect =
    Arc<dyn Fn(Identity) -> BoxFuture<'static, Result<Arc<Clasp>, String>> + Send + Sync>;

/// Builds a bridge, without starting it.
pub type Make = Arc<dyn Fn(&HostedBridge) -> Result<Box<dyn Bridge>, HostError> + Send + Sync>;

/// The wait before starting a failed bridge again: `first`, doubling up to
/// `max`, and back to `first` once a run has lasted `healthy`.
#[derive(Clone, Copy, Debug)]
pub struct Backoff {
    pub first: Duration,
    pub max: Duration,
    pub healthy: Duration,
}

impl Default for Backoff {
    fn default() -> Self {
        Self {
            first: Duration::from_secs(1),
            max: Duration::from_secs(60),
            healthy: Duration::from_secs(30),
        }
    }
}

/// A bridge's shared state, read for its status.
struct Shared {
    phase: Mutex<Phase>,
    namespace: Mutex<Option<String>>,
    restarts: AtomicU32,
    activity: Arc<Activity>,
}

impl Shared {
    fn new(enabled: bool) -> Arc<Self> {
        Arc::new(Self {
            phase: Mutex::new(if enabled {
                Phase::Starting { since: now_ms() }
            } else {
                Phase::Off
            }),
            namespace: Mutex::new(None),
            restarts: AtomicU32::new(0),
            activity: Arc::default(),
        })
    }

    fn set(&self, phase: Phase) {
        *self.phase.lock() = phase;
    }
}

struct Slot {
    bridge: HostedBridge,
    shared: Arc<Shared>,
    run: Option<(watch::Sender<bool>, JoinHandle<()>)>,
}

/// How a host runs its bridges.
#[derive(Clone)]
struct Runner {
    connect: Connect,
    make: Make,
    backoff: Backoff,
    give_up_after: Duration,
}

/// The bridges a host runs.
pub struct Host {
    runner: Runner,
    slots: Mutex<Vec<Slot>>,
    /// One change at a time, held across the waits for bridges to stop.
    changing: tokio::sync::Mutex<()>,
}

/// How long a bridge gets to stop before its task is ended.
const STOP_WAIT: Duration = Duration::from_secs(5);

fn create(bridge: &HostedBridge) -> Result<Box<dyn Bridge>, HostError> {
    crate::create_bridge(bridge.spec()?).map_err(|e| HostError::Config(e.to_string()))
}

impl Host {
    /// A host with no bridges; `connect` gives each bridge its client.
    pub fn new(connect: Connect) -> Self {
        Self {
            runner: Runner {
                connect,
                make: Arc::new(create),
                backoff: Backoff::default(),
                give_up_after: Duration::from_secs(15),
            },
            slots: Mutex::new(Vec::new()),
            changing: tokio::sync::Mutex::new(()),
        }
    }

    /// Build bridges with `make` rather than [`create_bridge`](crate::create_bridge).
    pub fn with_make(mut self, make: Make) -> Self {
        self.runner.make = make;
        self
    }

    pub fn with_backoff(mut self, backoff: Backoff) -> Self {
        self.runner.backoff = backoff;
        self
    }

    /// How long a bridge's client may stay disconnected before the bridge
    /// is started again with a new one.
    pub fn with_give_up_after(mut self, wait: Duration) -> Self {
        self.runner.give_up_after = wait;
        self
    }

    /// The bridges, as last applied.
    pub fn bridges(&self) -> Vec<HostedBridge> {
        self.slots.lock().iter().map(|s| s.bridge.clone()).collect()
    }

    /// Each bridge's status, in the order applied.
    pub fn statuses(&self) -> Vec<BridgeStatus> {
        self.slots.lock().iter().map(status).collect()
    }

    pub fn status(&self, id: &str) -> Option<BridgeStatus> {
        self.slots
            .lock()
            .iter()
            .find(|s| s.bridge.id == id)
            .map(status)
    }

    /// Run `bridges` and no others: stop those removed, switched off or
    /// changed, start those added, switched on or changed. One that did
    /// not change keeps running, and keeps its counts.
    pub async fn apply(&self, bridges: Vec<HostedBridge>) {
        let _one = self.changing.lock().await;
        let mut stopping = Vec::new();
        {
            let mut slots = self.slots.lock();
            let mut kept = Vec::with_capacity(bridges.len());
            let mut old: Vec<Slot> = std::mem::take(&mut *slots);
            for bridge in bridges {
                match old.iter().position(|s| s.bridge.id == bridge.id) {
                    Some(i) if old[i].bridge == bridge => kept.push(old.remove(i)),
                    found => {
                        if let Some(i) = found {
                            stopping.push(old.remove(i));
                        }
                        kept.push(Slot {
                            shared: Shared::new(bridge.enabled),
                            bridge,
                            run: None,
                        });
                    }
                }
            }
            stopping.extend(old);
            *slots = kept;
        }
        futures::future::join_all(stopping.into_iter().map(|slot| stop(slot.run))).await;
        let mut slots = self.slots.lock();
        for slot in slots.iter_mut() {
            if slot.bridge.enabled && slot.run.is_none() {
                slot.run = Some(self.runner.spawn(&slot.bridge, &slot.shared));
            }
        }
    }

    /// Stop bridge `id` and start it again. False if there is none, or it
    /// is switched off.
    pub async fn restart(&self, id: &str) -> bool {
        let _one = self.changing.lock().await;
        let run = {
            let mut slots = self.slots.lock();
            match slots
                .iter_mut()
                .find(|s| s.bridge.id == id && s.bridge.enabled)
            {
                Some(slot) => slot.run.take(),
                None => return false,
            }
        };
        stop(run).await;
        let mut slots = self.slots.lock();
        if let Some(slot) = slots.iter_mut().find(|s| s.bridge.id == id) {
            slot.shared.set(Phase::Starting { since: now_ms() });
            slot.run = Some(self.runner.spawn(&slot.bridge, &slot.shared));
        }
        true
    }

    /// Stop every bridge, all at once.
    pub async fn shutdown(&self) {
        let _one = self.changing.lock().await;
        let runs: Vec<_> = self
            .slots
            .lock()
            .iter_mut()
            .filter_map(|s| s.run.take())
            .collect();
        futures::future::join_all(runs.into_iter().map(|run| stop(Some(run)))).await;
    }
}

fn status(slot: &Slot) -> BridgeStatus {
    let shared = &slot.shared;
    let mut phase = shared.phase.lock().clone();
    if let (Phase::Starting { .. }, Some(since)) = (&phase, shared.activity.forwarding_since()) {
        phase = Phase::Running { since };
    }
    BridgeStatus {
        id: slot.bridge.id.clone(),
        phase,
        restarts: shared.restarts.load(Ordering::Relaxed),
        namespace: shared.namespace.lock().clone(),
        link: shared.activity.link(),
        last_error: shared.activity.last_error(),
        counts: shared.activity.counts(),
        reach: slot.bridge.reach(),
    }
}

/// Tell a run to stop and wait for it, ending it if it takes too long.
async fn stop(run: Option<(watch::Sender<bool>, JoinHandle<()>)>) {
    let Some((stop, mut task)) = run else {
        return;
    };
    let _ = stop.send(true);
    if tokio::time::timeout(STOP_WAIT, &mut task).await.is_err() {
        warn!("a bridge took over {STOP_WAIT:?} to stop; ending it");
        task.abort();
        let _ = task.await;
    }
}

/// Completes once a stop is asked for, or the host is gone.
async fn stopped(stop: &mut watch::Receiver<bool>) {
    let _ = stop.wait_for(|stop| *stop).await;
}

impl Runner {
    fn spawn(
        &self,
        bridge: &HostedBridge,
        shared: &Arc<Shared>,
    ) -> (watch::Sender<bool>, JoinHandle<()>) {
        let (stop, stop_rx) = watch::channel(false);
        let task = tokio::spawn(
            self.clone()
                .run(bridge.clone(), Arc::clone(shared), stop_rx),
        );
        (stop, task)
    }

    async fn run(self, bridge: HostedBridge, shared: Arc<Shared>, mut stop: watch::Receiver<bool>) {
        let mut wait = self.backoff.first;
        loop {
            shared.set(Phase::Starting { since: now_ms() });
            let started = Instant::now();
            // Not raced against the stop: `once` sees it and stops the
            // bridge, which gives its port or device back.
            let error = match self.once(&bridge, &shared, stop.clone()).await {
                Ok(()) => return,
                Err(_) if *stop.borrow() => return,
                Err(e) => e,
            };
            let why = crate::explain(&error.to_string(), &bridge.reach());
            if error.is_config() {
                warn!("bridge {}: {}", bridge.id, error);
                shared.set(Phase::Failed {
                    since: now_ms(),
                    error: why,
                });
                return;
            }
            if started.elapsed() >= self.backoff.healthy {
                wait = self.backoff.first;
            }
            warn!(
                "bridge {}: {}; starting it again in {:?}",
                bridge.id, error, wait
            );
            shared.set(Phase::Retrying {
                since: now_ms(),
                error: why,
                retry_at: now_ms() + wait.as_millis() as u64,
            });
            tokio::select! {
                _ = tokio::time::sleep(wait) => {}
                _ = stopped(&mut stop) => return,
            }
            shared.restarts.fetch_add(1, Ordering::Relaxed);
            wait = (wait * 2).min(self.backoff.max);
        }
    }

    /// One run: build, connect, forward until stopped or failed.
    async fn once(
        &self,
        bridge: &HostedBridge,
        shared: &Shared,
        mut stop: watch::Receiver<bool>,
    ) -> Result<(), HostError> {
        let made = (self.make)(bridge)?;
        let namespace = made.namespace().trim_end_matches('/').to_string();
        *shared.namespace.lock() = Some(namespace.clone());
        let connecting = (self.connect)(Identity {
            id: bridge.id.clone(),
            namespace,
        });
        let client = tokio::select! {
            client = connecting => client.map_err(HostError::Router)?,
            _ = stopped(&mut stop) => return Ok(()),
        };
        info!("bridge {} ({}) starting", bridge.id, bridge.protocol);
        let how = Forwarding {
            activity: Arc::clone(&shared.activity),
            give_up_after: Some(self.give_up_after),
        };
        let ran = forward_with(made, &client, stopped(&mut stop), how).await;
        client.close().await;
        ran
    }
}

#[cfg(test)]
#[path = "host_tests.rs"]
mod tests;
