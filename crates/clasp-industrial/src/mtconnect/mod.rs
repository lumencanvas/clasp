//! MTConnect machines through their agent, on the `mtconnect` crate.
//!
//! The gateway reads the agent's probe and brings in every data item of
//! its devices, with no list of points: a machine's data item is
//! `<namespace>/<device>/<name>`, its name or else its id, or with
//! `paths` under its components' names. It reads the current state, then
//! asks the agent what changed every `interval_ms`, so no observation is
//! missed between two asks; an agent that restarted is read again from
//! its probe. With `stream`, the agent is asked once and keeps sending
//! what changed, at most every `interval_ms`, with a heartbeat between;
//! an agent that does not stream is asked as before.
//!
//! Samples are numbers (a 3D one an array), events text (counts and
//! overrides numbers), data sets and tables maps, and a condition a map
//! of its worst `level` (`NORMAL`, `WARNING`, `FAULT`, `UNAVAILABLE`), that
//! one's `code` and `text`, and how many are `active`. A data item the
//! agent says is UNAVAILABLE keeps its last value with the quality
//! `unavailable`. MTConnect is read only: a write is refused and the value
//! put back.

mod settings;
mod values;

use async_trait::async_trait;
use clasp_bridge::{Bridge, BridgeConfig, BridgeError, BridgeEvent, Result};
use clasp_core::{
    AnnounceMessage, BundleMessage, Message, SetMessage, SignalDefinition, SignalMeta, SignalType,
    Value,
};
use mtconnect::{Category, Client, DataItem, Observation, Probe, Stream, Streams};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::engine::status::Status;
pub use settings::{Settings, OPTIONS};
use values::Conditions;

/// The quality of a data item the agent does not know.
const UNAVAILABLE: &str = "unavailable: the agent says the machine does not report it now";

/// How often a streaming agent says it is there when nothing changes, as
/// MTConnect's default.
const HEARTBEAT: Duration = Duration::from_secs(10);

/// A gateway to one agent.
pub struct MtConnectGateway {
    config: BridgeConfig,
    settings: Arc<Settings>,
    commands: Option<mpsc::Sender<(String, Value)>>,
    task: Option<JoinHandle<()>>,
}

impl MtConnectGateway {
    pub fn new(name: &str, settings: Settings) -> MtConnectGateway {
        MtConnectGateway {
            config: BridgeConfig {
                name: name.to_string(),
                protocol: "mtconnect".into(),
                bidirectional: true,
                options: HashMap::new(),
            },
            settings: Arc::new(settings),
            commands: None,
            task: None,
        }
    }
}

#[async_trait]
impl Bridge for MtConnectGateway {
    fn config(&self) -> &BridgeConfig {
        &self.config
    }

    async fn start(&mut self) -> Result<mpsc::Receiver<BridgeEvent>> {
        if self.is_running() {
            return Err(BridgeError::Other("already running".into()));
        }
        let client = Client::new(&self.settings.url, self.settings.timeout)
            .map_err(|e| BridgeError::ConnectionFailed(e.to_string()))?;
        let (events, receiver) = mpsc::channel(256);
        let (commands, inbox) = mpsc::channel(256);
        let gateway = Gateway::new(Arc::clone(&self.settings), client, events);
        self.commands = Some(commands);
        self.task = Some(tokio::spawn(gateway.run(inbox)));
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
        // Only a SET from a client is a write; what the router held is not.
        let Message::Set(set) = message else {
            return Ok(());
        };
        let Some(commands) = &self.commands else {
            return Err(BridgeError::Send("the gateway is not running".into()));
        };
        commands
            .send((set.address, set.value))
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

/// A data item the gateway brings in.
struct Item {
    address: String,
    data_item: DataItem,
    last: Option<Value>,
    quality: Option<String>,
    conditions: Conditions,
}

/// Where the gateway is with the agent.
struct Place {
    instance_id: u64,
    next: u64,
}

struct Gateway {
    settings: Arc<Settings>,
    client: Client,
    events: mpsc::Sender<BridgeEvent>,
    status: Status,
    items: HashMap<String, Item>,
    devices: usize,
    place: Option<Place>,
    pending: Vec<Message>,
    announce: bool,
    /// Streams are asked for: `stream`, until the agent answers one with
    /// a document.
    streams: bool,
}

impl Gateway {
    fn new(settings: Arc<Settings>, client: Client, events: mpsc::Sender<BridgeEvent>) -> Gateway {
        let status = Status::new(settings.target(), 0);
        let streams = settings.stream;
        Gateway {
            settings,
            client,
            events,
            status,
            items: HashMap::new(),
            devices: 0,
            place: None,
            pending: Vec::new(),
            announce: false,
            streams,
        }
    }

    async fn run(mut self, mut inbox: mpsc::Receiver<(String, Value)>) {
        self.flush().await;
        let mut at = tokio::time::Instant::now();
        let mut stream: Option<Stream> = None;
        // A streaming agent's status still goes out on time.
        let mut tick = tokio::time::interval(crate::engine::status::STATS_EVERY);
        loop {
            tokio::select! {
                write = inbox.recv() => match write {
                    Some((address, value)) => self.refuse(&address, &value),
                    None => break,
                },
                got = next(&mut stream), if stream.is_some() => {
                    if let Some(after) = self.streamed(got) {
                        stream = None;
                        at = tokio::time::Instant::now() + after;
                    }
                }
                _ = tokio::time::sleep_until(at), if stream.is_none() => {
                    let started = Instant::now();
                    let more = self.poll().await;
                    self.status.polls += 1;
                    self.status.poll_ms = started.elapsed().as_millis() as u64;
                    at = tokio::time::Instant::now()
                        + if more { Duration::ZERO } else { self.settings.interval };
                    if !more && self.streams && self.status_up() {
                        stream = self.open().await;
                    }
                }
                _ = tick.tick(), if stream.is_some() => {}
            }
            self.flush().await;
        }
        self.status.set("stopped", None);
        self.flush().await;
    }

    fn status_up(&self) -> bool {
        self.place.is_some() && self.status.error.is_none()
    }

    /// Ask the agent to stream from where the gateway is.
    async fn open(&mut self) -> Option<Stream> {
        let from = self.place.as_ref()?.next;
        let s = &self.settings;
        match self
            .client
            .stream(from, s.count, s.interval, HEARTBEAT)
            .await
        {
            Ok(stream) => Some(stream),
            Err(mtconnect::Error::NoStream(_)) => {
                tracing::warn!(
                    "{}: the agent does not stream: it is asked every {} ms instead",
                    s.target(),
                    s.interval.as_millis()
                );
                self.streams = false;
                None
            }
            // Asked again, then streamed, at the next interval.
            Err(e) => {
                self.status.errors += 1;
                self.status.set("down", Some(e.to_string()));
                None
            }
        }
    }

    /// Take what the stream sent. Some: the stream is done with, and the
    /// agent is to be asked after that long.
    fn streamed(
        &mut self,
        got: std::result::Result<Option<Streams>, mtconnect::Error>,
    ) -> Option<Duration> {
        let doc = match got {
            Ok(Some(doc)) => doc,
            // Ended: asked once, then streamed again.
            Ok(None) => return Some(self.settings.interval),
            // Overrun: the ask reads the current state.
            Err(e) if e.out_of_range() => return Some(Duration::ZERO),
            Err(e) => {
                self.status.errors += 1;
                self.status.set("down", Some(e.to_string()));
                return Some(self.settings.interval);
            }
        };
        let Some(place) = &self.place else {
            return Some(Duration::ZERO);
        };
        if doc.header.instance_id != place.instance_id {
            // The agent restarted: its devices may have changed too.
            self.place = None;
            return Some(Duration::ZERO);
        }
        let instance_id = place.instance_id;
        for o in &doc.observations {
            self.observe(o);
        }
        self.place = Some(Place {
            instance_id,
            next: doc.header.next_sequence,
        });
        self.status.polls += 1;
        self.status.set("up", None);
        None
    }

    /// Ask the agent what changed; true when it has more to give at once.
    async fn poll(&mut self) -> bool {
        match self.ask().await {
            Ok(more) => {
                self.status.set("up", None);
                more
            }
            Err(e) => {
                self.status.errors += 1;
                self.status.set("down", Some(e.to_string()));
                false
            }
        }
    }

    async fn ask(&mut self) -> std::result::Result<bool, mtconnect::Error> {
        let Some(place) = &self.place else {
            let probe = self.client.probe().await?;
            self.learn(&probe);
            self.current().await?;
            return Ok(false);
        };
        let (instance_id, from) = (place.instance_id, place.next);
        let changed = match self.client.sample(from, self.settings.count).await {
            Err(e) if e.out_of_range() => {
                // The agent no longer holds what came since the last ask:
                // its current state is what there is, unless it restarted
                // (and started its sequence numbers again below `from`).
                let now = self.client.current().await?;
                if now.header.instance_id != instance_id {
                    self.place = None;
                    return Ok(true);
                }
                self.take_current(now);
                return Ok(false);
            }
            other => other?,
        };
        if changed.header.instance_id != instance_id {
            // The agent restarted: its devices may have changed too.
            self.place = None;
            return Ok(true);
        }
        let more = changed.observations.len() >= self.settings.count as usize;
        for o in &changed.observations {
            self.observe(o);
        }
        self.place = Some(Place {
            instance_id,
            next: changed.header.next_sequence,
        });
        Ok(more)
    }

    async fn current(&mut self) -> std::result::Result<(), mtconnect::Error> {
        let now = self.client.current().await?;
        self.take_current(now);
        Ok(())
    }

    fn take_current(&mut self, now: Streams) {
        for o in &now.observations {
            self.observe(o);
        }
        self.place = Some(Place {
            instance_id: now.header.instance_id,
            next: now.header.next_sequence,
        });
    }

    /// Take the probe's data items, at their addresses.
    fn learn(&mut self, probe: &Probe) {
        let mut items = HashMap::new();
        let mut taken: HashMap<String, String> = HashMap::new();
        let mut devices = 0;
        for device in &probe.devices {
            let wanted = if self.settings.devices.is_empty() {
                !device.agent || self.settings.agent
            } else {
                self.settings.devices.iter().any(|d| d == &device.name)
            };
            if !wanted {
                continue;
            }
            devices += 1;
            let folder = segment(&device.name);
            let folder = if folder.starts_with('_') {
                format!("d{folder}")
            } else {
                folder
            };
            for data_item in &device.data_items {
                let mut at = vec![self.settings.namespace.clone(), folder.clone()];
                if self.settings.paths {
                    at.extend(data_item.path.iter().map(|p| segment(p)));
                }
                let mut address = format!("{}/{}", at.join("/"), segment(data_item.label()));
                // Two data items of a name: the second goes by its id.
                if taken.contains_key(&address) {
                    address = format!("{}/{}", at.join("/"), segment(&data_item.id));
                }
                if taken.contains_key(&address) {
                    continue;
                }
                taken.insert(address.clone(), data_item.id.clone());
                let kept = self.items.remove(&data_item.id);
                items.insert(
                    data_item.id.clone(),
                    Item {
                        address,
                        data_item: data_item.clone(),
                        last: kept.as_ref().and_then(|k| k.last.clone()),
                        quality: kept.and_then(|k| k.quality),
                        conditions: Conditions::default(),
                    },
                );
            }
        }
        self.items = items;
        self.devices = devices;
        self.announce = true;
    }

    fn observe(&mut self, o: &Observation) {
        let Some(item) = self.items.get_mut(&o.data_item_id) else {
            return;
        };
        let (value, unavailable) = match (&o.value, item.data_item.category) {
            (mtconnect::Value::Condition(c), _) => {
                item.conditions.take(c);
                (Some(item.conditions.value()), item.conditions.unavailable())
            }
            (mtconnect::Value::Unavailable, Category::Condition) => {
                (Some(item.conditions.value()), true)
            }
            (observed, _) => {
                let value = values::value(&item.data_item, observed);
                let unavailable = value.is_none();
                (value, unavailable)
            }
        };
        let quality = unavailable.then(|| UNAVAILABLE.to_string());
        let address = item.address.clone();
        if let Some(value) = value {
            if item.last.as_ref() != Some(&value) {
                item.last = Some(value.clone());
                self.set(address.clone(), value);
            }
        } else if item.last.is_none() {
            // Never known: say so, rather than leave the address empty.
            item.last = Some(Value::Null);
            self.set(address.clone(), Value::Null);
        }
        let item = self.items.get_mut(&o.data_item_id).expect("present");
        if item.quality != quality {
            item.quality = quality.clone();
            let at = self.quality_address(&address);
            self.set(at, quality.map_or(Value::Null, Value::String));
        }
    }

    /// A write: MTConnect has none, so it is refused and the value put
    /// back.
    fn refuse(&mut self, address: &str, value: &Value) {
        let Some(item) = self.items.values().find(|i| i.address == address) else {
            return;
        };
        let back = item.last.clone().unwrap_or(Value::Null);
        let point = self.relative(address).to_string();
        self.status.wrote(
            &point,
            value,
            Some("MTConnect is read only: a machine's agent takes no writes".into()),
        );
        self.set(address.to_string(), back);
    }

    fn relative<'a>(&self, address: &'a str) -> &'a str {
        address
            .strip_prefix(self.settings.namespace.as_str())
            .map_or(address, |a| a.trim_start_matches('/'))
    }

    fn quality_address(&self, address: &str) -> String {
        format!(
            "{}/_quality/{}",
            self.settings.namespace,
            self.relative(address)
        )
    }

    fn set(&mut self, address: String, value: Value) {
        self.pending.push(Message::Set(SetMessage {
            address,
            value,
            revision: None,
            lock: false,
            unlock: false,
            ttl: None,
        }));
    }

    async fn flush(&mut self) {
        self.status.points = self.items.len();
        self.status.bad = self.items.values().filter(|i| i.quality.is_some()).count();
        self.status.extra = vec![("devices", Value::Int(self.devices as i64))];
        if std::mem::take(&mut self.announce) {
            let announce = self.announcement();
            let _ = self
                .events
                .send(BridgeEvent::ToClasp(Box::new(Message::Announce(announce))))
                .await;
        }
        if let Some(status) = self.status.due(Instant::now()) {
            let at = format!("{}/_status", self.settings.namespace);
            self.set(at, status);
        }
        let mut messages = std::mem::take(&mut self.pending);
        let message = match messages.len() {
            0 => return,
            1 => messages.remove(0),
            _ => Message::Bundle(BundleMessage {
                timestamp: None,
                messages,
            }),
        };
        // The host has gone when this fails; the closed command channel
        // ends the loop.
        let _ = self
            .events
            .send(BridgeEvent::ToClasp(Box::new(message)))
            .await;
    }

    fn announcement(&self) -> AnnounceMessage {
        let mut signals: Vec<SignalDefinition> = self
            .items
            .values()
            .map(|i| SignalDefinition {
                address: i.address.clone(),
                signal_type: SignalType::Param,
                datatype: Some(values::datatype(&i.data_item).to_string()),
                access: Some("r".into()),
                meta: Some(SignalMeta {
                    unit: i.data_item.units.as_deref().map(values::unit),
                    range: None,
                    default: None,
                    description: Some(values::description(&i.data_item)),
                }),
            })
            .collect();
        signals.sort_by(|a, b| a.address.cmp(&b.address));
        let text = |s: String| Value::String(s);
        AnnounceMessage {
            namespace: self.settings.namespace.clone(),
            signals,
            meta: Some(HashMap::from([
                ("protocol".to_string(), text("mtconnect".into())),
                ("target".to_string(), text(self.settings.target())),
                (
                    "status".to_string(),
                    text(format!("{}/_status", self.settings.namespace)),
                ),
            ])),
        }
    }
}

/// The stream's next document; never, with none.
async fn next(
    stream: &mut Option<Stream>,
) -> std::result::Result<Option<Streams>, mtconnect::Error> {
    match stream {
        Some(stream) => stream.next().await,
        None => std::future::pending().await,
    }
}

/// A name as one address segment: letters, digits, `_`, `-` and `.` kept
/// as they are, anything else `_`.
fn segment(name: &str) -> String {
    let mut out = String::new();
    for c in name.trim().chars() {
        if c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.') {
            out.push(c);
        } else if !out.ends_with('_') {
            out.push('_');
        }
    }
    let out: String = out.chars().take(128).collect();
    if out.is_empty() {
        "_".to_string()
    } else {
        out
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
