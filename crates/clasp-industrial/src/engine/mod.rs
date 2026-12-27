//! The gateway loop for one device: connect, poll each group on time,
//! publish what changed, take writes in between, and report status.
//!
//! The device is the source of truth for its points. Values the router
//! held from before (a snapshot) are compared, never written: one that
//! differs from the device is corrected. A write the gateway refuses, or
//! the device refuses, puts the device's value back.

mod poll;
mod status;
mod writes;

use clasp_bridge::BridgeEvent;
use clasp_core::{BundleMessage, Message, SetMessage, Value};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tracing::{info, warn};

use crate::config::Device;
use crate::driver::{Driver, DriverError};
use crate::plan::{self, Block, Placed};
use status::Status;

/// What the bridge hands the engine.
#[derive(Debug)]
pub(crate) enum Command {
    /// Someone set or sent a value under the namespace.
    Write { address: String, value: Value },
    /// The router held this value from before.
    Held { address: String, value: Value },
}

const FIRST_RETRY: Duration = Duration::from_secs(1);
const LAST_RETRY: Duration = Duration::from_secs(30);

pub(crate) struct Engine {
    driver: Box<dyn Driver>,
    device: Arc<Device>,
    protocol: &'static str,
    /// The blocks of each poll group.
    plans: Vec<Vec<Block>>,
    /// When each group is next read.
    due: Vec<Instant>,
    by_address: HashMap<String, usize>,
    by_arm: HashMap<String, usize>,
    /// The last value published for each point.
    values: Vec<Option<Value>>,
    /// Why each point is bad, as published.
    bad: Vec<Option<String>>,
    armed: Vec<Option<Instant>>,
    status: Status,
    events: mpsc::Sender<BridgeEvent>,
    commands: mpsc::Receiver<Command>,
    /// Sets waiting to go out as one bundle.
    pending: Vec<(String, Value)>,
}

/// How a wait ended.
enum Woke {
    Command(Command),
    Stopped,
    Poll(usize),
    Retry,
}

impl Engine {
    pub(crate) fn new(
        driver: Box<dyn Driver>,
        device: Arc<Device>,
        protocol: &'static str,
        events: mpsc::Sender<BridgeEvent>,
        commands: mpsc::Receiver<Command>,
    ) -> Engine {
        let n = device.points.len();
        let plans = (0..device.groups.len())
            .map(|g| {
                let placed: Vec<Placed> = device
                    .points
                    .iter()
                    .enumerate()
                    .filter(|(_, p)| p.group == g && p.access.readable())
                    .map(|(index, p)| Placed {
                        index,
                        location: p.location,
                        units: driver.area(p.location.area).units(p.kind, p.location.bit),
                    })
                    .collect();
                plan::plan(
                    &placed,
                    |area| driver.area(area),
                    device.max_gap,
                    device.max_block,
                )
            })
            .collect();
        let by_address = device
            .points
            .iter()
            .enumerate()
            .map(|(i, p)| (p.address.clone(), i))
            .collect();
        let by_arm = device
            .points
            .iter()
            .enumerate()
            .filter(|(_, p)| p.arm.is_some())
            .map(|(i, p)| (device.arm_address(p), i))
            .collect();
        let status = Status::new(driver.describe(), n);
        Engine {
            due: vec![Instant::now(); device.groups.len()],
            plans,
            by_address,
            by_arm,
            values: vec![None; n],
            bad: vec![None; n],
            armed: vec![None; n],
            status,
            driver,
            device,
            protocol,
            events,
            commands,
            pending: Vec::new(),
        }
    }

    /// Run until the bridge stops (its command channel closes).
    pub(crate) async fn run(mut self) {
        let announce = crate::announce::announce(&self.device, self.protocol, &self.status.target);
        self.event(BridgeEvent::ToClasp(Box::new(Message::Announce(announce))))
            .await;
        self.flush().await;
        let mut retry = FIRST_RETRY;
        loop {
            match self.driver.connect().await {
                Ok(()) => {
                    info!("{}: connected", self.status.target);
                    let since = Instant::now();
                    self.status.set("up", None);
                    self.event(BridgeEvent::Connected).await;
                    self.due.iter_mut().for_each(|d| *d = since);
                    match self.connected().await {
                        Ok(()) => break,
                        Err(why) => {
                            warn!("{}: {}", self.status.target, why);
                            self.status.errors += 1;
                            self.driver.disconnect().await;
                            self.event(BridgeEvent::Disconnected {
                                reason: Some(why.to_string()),
                            })
                            .await;
                            self.status.set("down", Some(why.to_string()));
                            // A link that held a while starts the waits over.
                            if since.elapsed() > LAST_RETRY {
                                retry = FIRST_RETRY;
                            }
                        }
                    }
                }
                Err(why) => self.status.set("down", Some(why.to_string())),
            }
            self.flush().await;
            if !self.wait_to_retry(retry).await {
                break;
            }
            retry = (retry * 2).min(LAST_RETRY);
        }
        self.driver.disconnect().await;
        self.status.set("stopped", None);
        self.flush().await;
    }

    /// Poll and take writes until the link fails (`Err`) or the bridge
    /// stops (`Ok`).
    async fn connected(&mut self) -> Result<(), DriverError> {
        loop {
            let (group, at) = self
                .due
                .iter()
                .copied()
                .enumerate()
                .min_by_key(|(_, at)| *at)
                .expect("a device has the default group");
            let woke = tokio::select! {
                biased;
                command = self.commands.recv() => command.map_or(Woke::Stopped, Woke::Command),
                _ = tokio::time::sleep_until(at.into()) => Woke::Poll(group),
            };
            match woke {
                Woke::Stopped => return Ok(()),
                Woke::Command(command) => self.command(command).await?,
                Woke::Poll(group) => self.poll_group(group).await?,
                Woke::Retry => {}
            }
            self.flush().await;
        }
    }

    /// Wait `delay` before connecting again, refusing writes meanwhile.
    /// `false` when the bridge stopped.
    async fn wait_to_retry(&mut self, delay: Duration) -> bool {
        let until = tokio::time::Instant::now() + delay;
        loop {
            let woke = tokio::select! {
                command = self.commands.recv() => command.map_or(Woke::Stopped, Woke::Command),
                _ = tokio::time::sleep_until(until) => Woke::Retry,
            };
            match woke {
                Woke::Stopped => return false,
                Woke::Command(Command::Write { address, value }) => {
                    self.refuse_unconnected(&address, value).await
                }
                Woke::Command(Command::Held { .. }) | Woke::Poll(_) => {}
                Woke::Retry => return true,
            }
            self.flush().await;
        }
    }

    async fn command(&mut self, command: Command) -> Result<(), DriverError> {
        match command {
            Command::Write { address, value } => self.write(&address, value).await,
            Command::Held { address, value } => {
                self.held(&address, &value);
                Ok(())
            }
        }
    }

    /// Queue a SET of `address` for the next flush.
    fn publish(&mut self, address: String, value: Value) {
        self.pending.push((address, value));
    }

    /// Send what is queued, and the status if it is due.
    async fn flush(&mut self) {
        if let Some(status) = self.status.due(Instant::now()) {
            self.pending.push((self.device.status_address(), status));
        }
        let mut sets: Vec<Message> = std::mem::take(&mut self.pending)
            .into_iter()
            .map(|(address, value)| {
                Message::Set(SetMessage {
                    address,
                    value,
                    revision: None,
                    lock: false,
                    unlock: false,
                    ttl: None,
                })
            })
            .collect();
        let message = match sets.len() {
            0 => return,
            1 => sets.remove(0),
            _ => Message::Bundle(BundleMessage {
                timestamp: None,
                messages: sets,
            }),
        };
        self.event(BridgeEvent::ToClasp(Box::new(message))).await;
    }

    async fn event(&mut self, event: BridgeEvent) {
        // The host has gone when this fails; the next command read ends
        // the loop.
        let _ = self.events.send(event).await;
    }
}

#[cfg(test)]
mod tests;
