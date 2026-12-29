//! An industrial device as a CLASP bridge.

use async_trait::async_trait;
use clasp_bridge::{Bridge, BridgeConfig, BridgeError, BridgeEvent, Result};
use clasp_core::{Message, Value};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::config::Device;
use crate::driver::Driver;
use crate::engine::{Command, Engine};

/// Makes a fresh driver for the device at each start.
pub type MakeDriver =
    Box<dyn Fn(&Device) -> std::result::Result<Box<dyn Driver>, String> + Send + Sync>;

/// A device's points as params under its namespace, read through a
/// protocol driver. It keeps values the router held apart from writes
/// ([`Bridge::sends_held_values`] is false), so restarting a gateway never
/// writes old setpoints back.
pub struct IndustrialBridge {
    config: BridgeConfig,
    device: Arc<Device>,
    protocol: &'static str,
    make: MakeDriver,
    commands: Option<mpsc::Sender<Command>>,
    task: Option<JoinHandle<()>>,
}

impl IndustrialBridge {
    pub fn new(name: &str, protocol: &'static str, device: Device, make: MakeDriver) -> Self {
        IndustrialBridge {
            config: BridgeConfig {
                name: name.to_string(),
                protocol: protocol.to_string(),
                bidirectional: true,
                options: HashMap::new(),
            },
            device: Arc::new(device),
            protocol,
            make,
            commands: None,
            task: None,
        }
    }

    pub fn device(&self) -> &Device {
        &self.device
    }

    async fn command(&self, command: Command) -> Result<()> {
        let Some(commands) = &self.commands else {
            return Err(BridgeError::Send("the gateway is not running".into()));
        };
        commands
            .send(command)
            .await
            .map_err(|_| BridgeError::Send("the gateway has stopped".into()))
    }
}

#[async_trait]
impl Bridge for IndustrialBridge {
    fn config(&self) -> &BridgeConfig {
        &self.config
    }

    async fn start(&mut self) -> Result<mpsc::Receiver<BridgeEvent>> {
        if self.is_running() {
            return Err(BridgeError::Other("already running".into()));
        }
        let driver = (self.make)(&self.device).map_err(BridgeError::Mapping)?;
        let (events, receiver) = mpsc::channel(256);
        let (commands, inbox) = mpsc::channel(256);
        let engine = Engine::new(
            driver,
            Arc::clone(&self.device),
            self.protocol,
            events,
            inbox,
        );
        self.commands = Some(commands);
        self.task = Some(tokio::spawn(engine.run()));
        Ok(receiver)
    }

    async fn stop(&mut self) -> Result<()> {
        // Closing the command channel ends the engine after the read or
        // write in hand.
        self.commands = None;
        if let Some(mut task) = self.task.take() {
            if tokio::time::timeout(Duration::from_secs(5), &mut task)
                .await
                .is_err()
            {
                task.abort();
            }
        }
        Ok(())
    }

    async fn send(&self, message: Message) -> Result<()> {
        match message {
            Message::Set(set) => {
                self.command(Command::Write {
                    address: set.address,
                    value: set.value,
                    at: Instant::now(),
                })
                .await
            }
            Message::Publish(publish) => match publish.value.or(publish.payload) {
                // An event or stream with no value is no write, and only
                // a SET clears one: a null releases a BACnet command.
                None | Some(Value::Null) => Ok(()),
                Some(value) => {
                    self.command(Command::Write {
                        address: publish.address,
                        value,
                        at: Instant::now(),
                    })
                    .await
                }
            },
            Message::Snapshot(snapshot) => {
                for param in snapshot.params {
                    self.command(Command::Held {
                        address: param.address,
                        value: param.value,
                    })
                    .await?;
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn is_running(&self) -> bool {
        self.task.as_ref().is_some_and(|t| !t.is_finished())
    }

    fn namespace(&self) -> &str {
        &self.device.namespace
    }

    fn sends_held_values(&self) -> bool {
        false
    }
}
