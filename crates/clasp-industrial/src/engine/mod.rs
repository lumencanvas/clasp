//! The gateway loop for one device: connect, poll each group on time (or
//! wait for what the device sends), publish what changed, take writes in
//! between, and report status.
//!
//! The device is the source of truth for its points. Values the router
//! held from before (a snapshot) are compared, never written: one that
//! differs from the device is corrected. A write the gateway refuses, or
//! the device refuses, puts the device's value back.

mod poll;
mod put_back;
pub(crate) mod status;
mod writes;

use clasp_bridge::BridgeEvent;
use clasp_core::{BundleMessage, Message, PublishMessage, SetMessage, SignalType, Value};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tracing::{info, warn};

use crate::config::Device;
use crate::driver::{Driver, DriverError, Reading};
use status::Status;

/// What the bridge hands the engine.
#[derive(Debug)]
pub(crate) enum Command {
    /// Someone set or sent a value under the namespace, at `at`.
    Write {
        address: String,
        value: Value,
        at: Instant,
    },
    /// The router held this value from before.
    Held { address: String, value: Value },
}

const FIRST_RETRY: Duration = Duration::from_secs(1);
const LAST_RETRY: Duration = Duration::from_secs(30);

pub(crate) struct Engine {
    driver: Box<dyn Driver>,
    device: Arc<Device>,
    protocol: &'static str,
    /// When each group is next read (unused when the device pushes).
    due: Vec<Instant>,
    by_address: HashMap<String, usize>,
    by_arm: HashMap<String, usize>,
    /// The last value published for each point.
    values: Vec<Option<Value>>,
    /// Why each point is bad, as published.
    bad: Vec<Option<String>>,
    /// Whether each point's reason is a doubt (its value still
    /// published) rather than a value not read.
    doubt: Vec<bool>,
    armed: Vec<Option<Instant>>,
    status: Status,
    events: mpsc::Sender<BridgeEvent>,
    commands: mpsc::Receiver<Command>,
    /// Sets waiting to go out as one bundle.
    pending: Vec<(String, Value)>,
    /// Where a pushing driver puts what changed.
    pushed: Vec<(usize, Reading)>,
    /// When each point's value last went back over a refused write.
    put_back: Vec<put_back::PutBack>,
}

/// How a wait ended.
enum Woke {
    Command(Command),
    Stopped,
    Poll(usize),
    Pushed(Result<(), DriverError>),
    Retry,
    PutBack,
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
            by_address,
            by_arm,
            values: vec![None; n],
            bad: vec![None; n],
            doubt: vec![false; n],
            armed: vec![None; n],
            status,
            driver,
            device,
            protocol,
            events,
            commands,
            pending: Vec::new(),
            pushed: Vec::new(),
            put_back: vec![Default::default(); n],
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

    /// Poll (or wait for what the device sends) and take writes until the
    /// link fails (`Err`) or the bridge stops (`Ok`).
    async fn connected(&mut self) -> Result<(), DriverError> {
        let polls = !self.driver.pushes();
        // A pushing device's status still goes out on time.
        let mut tick = tokio::time::interval(status::STATS_EVERY);
        loop {
            let (group, at) = self
                .due
                .iter()
                .copied()
                .enumerate()
                .min_by_key(|(_, at)| *at)
                .expect("a device has the default group");
            let back = self.next_put_back();
            let woke = tokio::select! {
                biased;
                command = self.commands.recv() => command.map_or(Woke::Stopped, Woke::Command),
                pushed = self.driver.changes(&mut self.pushed) => Woke::Pushed(pushed),
                _ = tokio::time::sleep_until(at.into()), if polls => Woke::Poll(group),
                _ = tokio::time::sleep_until(back.unwrap_or(at).into()), if back.is_some() => Woke::PutBack,
                _ = tick.tick(), if !polls => Woke::Retry,
            };
            match woke {
                Woke::Stopped => return Ok(()),
                Woke::Command(command) => self.command(command).await?,
                Woke::Poll(group) => self.poll_group(group).await?,
                Woke::Pushed(result) => {
                    let readings = std::mem::take(&mut self.pushed);
                    self.apply(readings);
                    result?;
                }
                Woke::PutBack => self.put_back_owed().await,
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
            let back = self.next_put_back();
            let woke = tokio::select! {
                command = self.commands.recv() => command.map_or(Woke::Stopped, Woke::Command),
                _ = tokio::time::sleep_until(back.map_or(until, Into::into)), if back.is_some() => Woke::PutBack,
                _ = tokio::time::sleep_until(until) => Woke::Retry,
            };
            match woke {
                Woke::Stopped => return false,
                Woke::Command(Command::Write { address, value, .. }) => {
                    self.refuse_unconnected(&address, value).await
                }
                // A quality reason the router kept is still taken, so a
                // good read once back clears it.
                Woke::Command(Command::Held { address, value }) => self.held(&address, &value),
                Woke::Poll(_) | Woke::Pushed(_) => {}
                Woke::PutBack => self.put_back_owed().await,
                Woke::Retry => return true,
            }
            self.flush().await;
        }
    }

    async fn command(&mut self, command: Command) -> Result<(), DriverError> {
        match command {
            Command::Write { address, value, at } => self.write(&address, value, at).await,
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
        self.status.counters = self.driver.counters();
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
        for (at, value) in self.driver.events() {
            sets.push(Message::Publish(PublishMessage {
                address: format!("{}/{}", self.device.namespace, at.trim_start_matches('/')),
                signal: Some(SignalType::Event),
                value: Some(value),
                payload: None,
                samples: None,
                rate: None,
                id: None,
                phase: None,
                timestamp: None,
                timeline: None,
            }));
        }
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
mod push_tests;
#[cfg(test)]
mod put_back_tests;
#[cfg(test)]
mod tests;
