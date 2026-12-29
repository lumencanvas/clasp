//! The gateway every profile runs in, as a CLASP bridge.

use async_trait::async_trait;
use clasp_bridge::{Bridge, BridgeConfig, BridgeError, BridgeEvent, Result};
use clasp_core::{Message, Value};
use rumqttc::{AsyncClient, QoS, SubscribeFilter};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{self, UnboundedReceiver};
use tokio::task::JoinHandle;

use super::{Happening, Out, Profile, Settings, Spec};
use crate::engine::status::Status;
use crate::mqtt::link::{self, Incoming};

mod flush;
mod points;
mod writes;

/// Makes a fresh profile each time the gateway starts.
pub type Make = Box<dyn Fn() -> Box<dyn Profile> + Send + Sync>;

/// A gateway for one profile. Like every industrial gateway it keeps the
/// values a router held apart from writes: the devices are the source of
/// truth.
pub struct ProfileGateway {
    config: BridgeConfig,
    settings: Arc<Settings>,
    make: Make,
    commands: Option<mpsc::Sender<Command>>,
    task: Option<JoinHandle<()>>,
}

enum Command {
    Write { address: String, value: Value },
}

impl ProfileGateway {
    pub fn new(name: &str, settings: Settings, make: Make) -> ProfileGateway {
        ProfileGateway {
            config: BridgeConfig {
                name: name.to_string(),
                protocol: settings.protocol.to_string(),
                bidirectional: true,
                options: HashMap::new(),
            },
            settings: Arc::new(settings),
            make,
            commands: None,
            task: None,
        }
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }
}

#[async_trait]
impl Bridge for ProfileGateway {
    fn config(&self) -> &BridgeConfig {
        &self.config
    }

    async fn start(&mut self) -> Result<mpsc::Receiver<BridgeEvent>> {
        if self.is_running() {
            return Err(BridgeError::Other("already running".into()));
        }
        let settings = Arc::clone(&self.settings);
        let (client, incoming, link) =
            link::open(settings.connection.mqtt_options()?, settings.broker_url());
        let (events, receiver) = mpsc::channel(256);
        let (commands, inbox) = mpsc::channel(256);
        let gateway = Gateway::new(settings, (self.make)(), events, client);
        self.commands = Some(commands);
        self.task = Some(tokio::spawn(gateway.run(inbox, incoming, link)));
        Ok(receiver)
    }

    async fn stop(&mut self) -> Result<()> {
        self.commands = None;
        if let Some(mut task) = self.task.take() {
            if tokio::time::timeout(Duration::from_secs(6), &mut task)
                .await
                .is_err()
            {
                task.abort();
            }
        }
        Ok(())
    }

    async fn send(&self, message: Message) -> Result<()> {
        let (address, value) = match message {
            Message::Set(set) => (set.address, set.value),
            // An event or stream with no value is no write: only a SET
            // clears one.
            Message::Publish(publish) => match publish.value.or(publish.payload) {
                None | Some(Value::Null) => return Ok(()),
                Some(value) => (publish.address, value),
            },
            // Values the router held are not written to the devices.
            _ => return Ok(()),
        };
        let Some(commands) = &self.commands else {
            return Err(BridgeError::Send("the gateway is not running".into()));
        };
        commands
            .send(Command::Write { address, value })
            .await
            .map_err(|_| BridgeError::Send("the gateway has stopped".into()))
    }

    fn is_running(&self) -> bool {
        self.task.as_ref().is_some_and(|t| !t.is_finished())
    }

    fn namespace(&self) -> &str {
        &self.settings.namespace
    }

    fn sends_held_values(&self) -> bool {
        false
    }
}

/// A point the gateway knows, at its address.
struct Known {
    device: String,
    spec: Spec,
    /// Learned from a value, not described by the software.
    learned: bool,
    last: Option<Value>,
    /// Why the device says it has no good value.
    bad: Option<String>,
    /// The quality last published.
    quality: Option<String>,
}

/// A device the gateway knows.
struct Unit {
    /// Its address folder under the namespace.
    folder: String,
    online: Option<bool>,
    /// When it last reported a value.
    seen: Option<Instant>,
    stale: bool,
}

/// What runs while the gateway does.
struct Gateway {
    settings: Arc<Settings>,
    profile: Box<dyn Profile>,
    events: mpsc::Sender<BridgeEvent>,
    client: AsyncClient,
    status: Status,
    points: HashMap<String, Known>,
    by_key: HashMap<(String, String), String>,
    devices: HashMap<String, Unit>,
    /// The broker took the connection.
    up: bool,
    /// The software said it is running, or stopped.
    source: Option<bool>,
    hint: Option<String>,
    link_error: Option<String>,
    pending: Vec<Message>,
    announce: bool,
    /// Writes sent, waiting for the device to say a new value.
    waiting: HashMap<String, (Instant, Value)>,
    /// Writes sent, waiting for the software's answer.
    answers: HashMap<u64, (String, Value, Instant)>,
    /// When a point's value last went back over a refused write, and
    /// whether another is owed once a second has passed.
    backs: HashMap<String, (Instant, bool)>,
}

impl Gateway {
    fn new(
        settings: Arc<Settings>,
        profile: Box<dyn Profile>,
        events: mpsc::Sender<BridgeEvent>,
        client: AsyncClient,
    ) -> Gateway {
        let status = Status::unpolled(settings.target(), 0);
        Gateway {
            settings,
            profile,
            events,
            client,
            status,
            points: HashMap::new(),
            by_key: HashMap::new(),
            devices: HashMap::new(),
            up: false,
            source: None,
            hint: None,
            link_error: None,
            pending: Vec::new(),
            announce: false,
            waiting: HashMap::new(),
            answers: HashMap::new(),
            backs: HashMap::new(),
        }
    }

    fn qos(&self) -> QoS {
        if self.profile.at_most_once() {
            QoS::AtMostOnce
        } else {
            QoS::AtLeastOnce
        }
    }

    async fn run(
        mut self,
        mut inbox: mpsc::Receiver<Command>,
        mut incoming: UnboundedReceiver<Incoming>,
        mut link: JoinHandle<()>,
    ) {
        self.flush().await;
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        loop {
            tokio::select! {
                command = inbox.recv() => match command {
                    Some(Command::Write { address, value }) => self.write(&address, value).await,
                    None => break,
                },
                Some(said) = incoming.recv() => {
                    self.incoming(said).await;
                    // Take what else has come, so a burst goes out together.
                    for _ in 0..1024 {
                        let Ok(said) = incoming.try_recv() else { break };
                        self.incoming(said).await;
                    }
                }
                _ = tick.tick() => {
                    let now = Instant::now();
                    let said = self.profile.tick(now);
                    self.apply(said).await;
                    self.expire(now);
                    self.stale(now);
                }
            }
            self.flush().await;
        }
        let _ = self.client.try_disconnect();
        drop(incoming);
        if tokio::time::timeout(Duration::from_secs(2), &mut link)
            .await
            .is_err()
        {
            link.abort();
        }
        self.status.set("stopped", None);
        self.flush().await;
    }

    async fn incoming(&mut self, said: Incoming) {
        match said {
            Incoming::Up => {
                self.up = true;
                self.link_error = None;
                self.source = None;
                self.refresh_all();
                let said = self.profile.connected(Instant::now());
                self.apply(said).await;
            }
            Incoming::Down(why) => {
                self.up = false;
                self.link_error = Some(why);
                self.refresh_all();
            }
            Incoming::Message(topic, payload) => {
                let said = self.profile.message(&topic, &payload, Instant::now());
                self.apply(said).await;
            }
        }
        self.state();
    }

    async fn apply(&mut self, said: Vec<Happening>) {
        for happening in said {
            match happening {
                Happening::Send(out) => {
                    self.send(out);
                }
                Happening::Answer(token, outcome) => self.answered(token, outcome),
                other => self.happen(other),
            }
        }
        self.state();
    }

    /// Publish or subscribe; false when the broker is away or the client
    /// cannot take more. Never waits: what is sent while the broker is
    /// away would only queue up behind it.
    fn send(&mut self, out: Out) -> bool {
        if !self.up {
            return false;
        }
        let qos = self.qos();
        let sent = match out {
            Out::Publish { topic, payload } => self.client.try_publish(topic, qos, false, payload),
            Out::Subscribe(filters) if filters.is_empty() => Ok(()),
            Out::Subscribe(filters) => {
                let filters = filters.into_iter().map(|f| SubscribeFilter::new(f, qos));
                self.client.try_subscribe_many(filters)
            }
        };
        sent.is_ok()
    }

    /// The status's state from the broker and the software.
    fn state(&mut self) {
        if !self.up {
            let why = self.link_error.clone();
            if why.is_some() {
                self.status.set("down", why);
            }
            return;
        }
        if self.source == Some(false) {
            let why = format!("{} says it is offline", self.profile.source());
            self.status.set("down", Some(why));
        } else {
            self.status.set("up", self.hint.clone());
        }
    }
}
