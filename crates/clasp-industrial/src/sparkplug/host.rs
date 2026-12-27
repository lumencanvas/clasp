//! The Sparkplug host gateway as a CLASP bridge.

use async_trait::async_trait;
use clasp_bridge::{Bridge, BridgeConfig, BridgeError, BridgeEvent, Result};
use clasp_core::{Message, Value};
use rumqttc::MqttOptions;
use srad_app::generic_app::{ApplicationBuilder, RebirthConfig};
use srad_app::{AppClient, NamespaceSubConfig, SubscriptionConfig};
use srad_types::payload::DataType;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{self, UnboundedReceiver};
use tokio::task::JoinHandle;

use super::mqtt::{self, Link};
use super::names;
use super::store::{Happening, Reading, Store, Who};
use super::Settings;
use crate::engine::status::Status;

mod flush;
mod writes;

/// The Sparkplug host gateway. Like every industrial gateway it keeps the
/// values a router held apart from writes: the edge nodes are the source of
/// truth.
pub struct SparkplugHost {
    config: BridgeConfig,
    settings: Arc<Settings>,
    commands: Option<mpsc::Sender<Command>>,
    task: Option<JoinHandle<()>>,
}

enum Command {
    Write { address: String, value: Value },
}

impl SparkplugHost {
    pub fn new(name: &str, settings: Settings) -> SparkplugHost {
        SparkplugHost {
            config: BridgeConfig {
                name: name.to_string(),
                protocol: "sparkplug".to_string(),
                bidirectional: true,
                options: HashMap::new(),
            },
            settings: Arc::new(settings),
            commands: None,
            task: None,
        }
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    fn options(&self) -> Result<MqttOptions> {
        let s = &self.settings;
        let mut options = MqttOptions::new(&s.client_id, &s.broker.host, s.broker.port);
        options.set_keep_alive(s.keep_alive);
        // rumqttc's default of 10 KiB is less than a birth from an edge
        // node with a few hundred metrics.
        options.set_max_packet_size(super::MOST_PACKET, super::MOST_PACKET);
        if let Some(user) = &s.username {
            options.set_credentials(user, s.password.as_deref().unwrap_or(""));
        }
        if s.broker.tls {
            options.set_transport(clasp_bridge::mqtt::tls_transport_for(s.tls_ca.clone())?);
        }
        Ok(options)
    }
}

fn rebirths(on: bool) -> RebirthConfig {
    if on {
        return RebirthConfig::default();
    }
    RebirthConfig {
        rebirth_cooldown: Duration::from_secs(5),
        invalid_payload: false,
        out_of_sync_bdseq: false,
        unknown_node: false,
        unknown_device: false,
        unknown_metric: false,
        reorder_failure: false,
        recorded_state_stale: false,
        reorder_timeout: None,
    }
}

#[async_trait]
impl Bridge for SparkplugHost {
    fn config(&self) -> &BridgeConfig {
        &self.config
    }

    async fn start(&mut self) -> Result<mpsc::Receiver<BridgeEvent>> {
        if self.is_running() {
            return Err(BridgeError::Other("already running".into()));
        }
        let settings = Arc::clone(&self.settings);
        let (links, link_inbox) = mpsc::unbounded_channel();
        let (tell, happenings) = mpsc::unbounded_channel();
        let (event_loop, client) = mqtt::connect(self.options()?, settings.broker_url(), links);
        let subscription = if settings.groups.is_empty() {
            SubscriptionConfig::AllGroups
        } else {
            SubscriptionConfig::Custom(
                settings
                    .groups
                    .iter()
                    .map(|g| NamespaceSubConfig::Group {
                        group_id: g.clone(),
                    })
                    .collect(),
            )
        };
        let (app, app_client) = ApplicationBuilder::new(
            settings.host_id.clone(),
            event_loop,
            client.clone(),
            subscription,
        )
        .with_rebirth_config(rebirths(settings.rebirth))
        .resequence_messages(settings.rebirth)
        .on_node_created(move |node| {
            let id = node.id().clone();
            let who = Who {
                group: id.group.clone(),
                node: id.node.clone(),
                device: None,
            };
            node.register_metric_store(Store::new(who, tell.clone()));
            let tell = tell.clone();
            node.on_device_created(move |device| {
                let who = Who {
                    group: id.group.clone(),
                    node: id.node.clone(),
                    device: Some(device.name().to_string()),
                };
                device.register_metric_store(Store::new(who, tell.clone()));
            });
        })
        .build();
        let app_task = tokio::spawn(app.run());
        let (events, receiver) = mpsc::channel(256);
        let (commands, inbox) = mpsc::channel(256);
        let gateway = Gateway::new(settings, events, client);
        self.commands = Some(commands);
        self.task = Some(tokio::spawn(
            gateway.run(inbox, link_inbox, happenings, app_client, app_task),
        ));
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
            Message::Publish(publish) => (
                publish.address,
                publish.value.or(publish.payload).unwrap_or(Value::Null),
            ),
            // Values the router held are not written to the nodes.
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

/// A metric the gateway knows, at its address.
struct Known {
    who: Who,
    name: String,
    alias: Option<u64>,
    datatype: DataType,
    last: Option<Value>,
    quality: Option<String>,
    unit: Option<String>,
    range: Option<(f64, f64)>,
    description: Option<String>,
    read_only: bool,
}

/// What runs while the gateway does: the metrics, the nodes online, what
/// is waiting to go to the router.
struct Gateway {
    settings: Arc<Settings>,
    events: mpsc::Sender<BridgeEvent>,
    client: mqtt::Client,
    status: Status,
    metrics: HashMap<String, Known>,
    by_name: HashMap<(Who, String), String>,
    online: HashSet<Who>,
    pending: Vec<(String, Value)>,
    announce: bool,
    /// Writes sent, waiting for the node to say the new value.
    waiting: HashMap<String, (Instant, Value)>,
}

impl Gateway {
    fn new(
        settings: Arc<Settings>,
        events: mpsc::Sender<BridgeEvent>,
        client: mqtt::Client,
    ) -> Gateway {
        let status = Status::new(settings.target(), 0);
        Gateway {
            settings,
            events,
            client,
            status,
            metrics: HashMap::new(),
            by_name: HashMap::new(),
            online: HashSet::new(),
            pending: Vec::new(),
            announce: false,
            waiting: HashMap::new(),
        }
    }

    async fn run(
        mut self,
        mut inbox: mpsc::Receiver<Command>,
        mut links: UnboundedReceiver<Link>,
        mut happenings: UnboundedReceiver<Happening>,
        app: AppClient,
        mut app_task: JoinHandle<()>,
    ) {
        self.flush().await;
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        loop {
            tokio::select! {
                command = inbox.recv() => match command {
                    Some(Command::Write { address, value }) => self.write(&address, value).await,
                    None => break,
                },
                Some(link) = links.recv() => self.link(link),
                Some(happening) = happenings.recv() => {
                    self.happen(happening);
                    // Take what else has come, so a burst goes out together.
                    for _ in 0..1024 {
                        let Ok(happening) = happenings.try_recv() else { break };
                        self.happen(happening);
                    }
                }
                _ = tick.tick() => self.expire(Instant::now()),
            }
            self.flush().await;
        }
        app.cancel().await;
        if tokio::time::timeout(Duration::from_secs(3), &mut app_task)
            .await
            .is_err()
        {
            app_task.abort();
        }
        self.status.set("stopped", None);
        self.flush().await;
    }

    fn link(&mut self, link: Link) {
        match link {
            Link::Up => self.status.set("up", None),
            Link::Down(why) => self.status.set("down", Some(why)),
        }
    }

    fn happen(&mut self, happening: Happening) {
        match happening {
            Happening::Birth(who, born) => {
                self.online.insert(who.clone());
                let mut before: HashMap<String, Known> = HashMap::new();
                let theirs: Vec<String> = self
                    .metrics
                    .iter()
                    .filter(|(_, k)| k.who == who)
                    .map(|(a, _)| a.clone())
                    .collect();
                for address in theirs {
                    if let Some(known) = self.metrics.remove(&address) {
                        self.by_name.remove(&(who.clone(), known.name.clone()));
                        before.insert(known.name.clone(), known);
                    }
                }
                for b in born {
                    let address = self.place(&who, &b.reading.name);
                    let old = before.remove(&b.reading.name);
                    self.metrics.insert(
                        address.clone(),
                        Known {
                            who: who.clone(),
                            name: b.reading.name.clone(),
                            alias: b.alias,
                            datatype: b.datatype,
                            last: old.as_ref().and_then(|k| k.last.clone()),
                            quality: old.and_then(|k| k.quality),
                            unit: b.unit,
                            range: b.range,
                            description: b.description,
                            read_only: b.read_only,
                        },
                    );
                    self.reading(&address, b.reading);
                }
                self.announce = true;
            }
            Happening::Data(who, readings) => {
                for reading in readings {
                    let key = (who.clone(), reading.name.clone());
                    if let Some(address) = self.by_name.get(&key).cloned() {
                        self.waiting.remove(&address);
                        self.reading(&address, reading);
                    }
                }
            }
            Happening::Stale(who) => {
                // A node's death takes its devices with it.
                let under = |w: &Who| {
                    w.group == who.group
                        && w.node == who.node
                        && (who.device.is_none() || w.device == who.device)
                };
                self.online.retain(|w| !under(w));
                let addresses: Vec<String> = self
                    .metrics
                    .iter()
                    .filter(|(_, k)| under(&k.who))
                    .map(|(a, _)| a.clone())
                    .collect();
                for address in addresses {
                    self.quality(&address, Some("offline".into()));
                }
            }
        }
    }

    /// The address for `who`'s metric `name`, made unique.
    fn place(&mut self, who: &Who, name: &str) -> String {
        let mut group = names::segment(&who.group);
        if group.starts_with('_') {
            // Not to land on the gateway's own _status or _quality.
            group.insert(0, 'g');
        }
        let device = who
            .device
            .as_deref()
            .map(|d| format!("/{}", names::segment(d)))
            .unwrap_or_default();
        let base = format!(
            "{}/{group}/{}{device}/{}",
            self.settings.namespace,
            names::segment(&who.node),
            names::path(name)
        );
        let mut address = base.clone();
        let mut n = 2;
        while self.metrics.contains_key(&address) {
            address = format!("{base}_{n}");
            n += 1;
        }
        self.by_name
            .insert((who.clone(), name.to_string()), address.clone());
        address
    }

    /// Publish what `reading` says of the metric at `address`: its value
    /// unless the value is null, does not decode, or its quality is bad;
    /// and why it is not good.
    fn reading(&mut self, address: &str, reading: Reading) {
        let (value, quality) = match reading.value {
            Err(why) => (None, Some(why)),
            Ok(None) => (None, Some(reading.quality.unwrap_or_else(|| "null".into()))),
            Ok(Some(value)) => {
                let shown = reading
                    .quality
                    .as_deref()
                    .is_none_or(|q| q.starts_with("uncertain"));
                (shown.then_some(value), reading.quality)
            }
        };
        if let Some(value) = value {
            if let Some(known) = self.metrics.get_mut(address) {
                if known.last.as_ref() != Some(&value) {
                    known.last = Some(value.clone());
                    self.pending.push((address.to_string(), value));
                }
            }
        }
        self.quality(address, quality);
    }

    fn quality(&mut self, address: &str, quality: Option<String>) {
        let Some(known) = self.metrics.get_mut(address) else {
            return;
        };
        if known.quality == quality {
            return;
        }
        known.quality = quality.clone();
        let at = format!(
            "{}/_quality/{}",
            self.settings.namespace,
            self.relative(address)
        );
        self.pending
            .push((at, quality.map_or(Value::Null, Value::String)));
    }

    fn relative<'a>(&self, address: &'a str) -> &'a str {
        address
            .strip_prefix(self.settings.namespace.as_str())
            .map_or(address, |a| a.trim_start_matches('/'))
    }
}
