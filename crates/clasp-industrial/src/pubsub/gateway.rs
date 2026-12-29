//! The gateway's task: listening on UDP or a broker, asking publishers for
//! metadata, and publishing what the data sets say.

use clasp_bridge::BridgeEvent;
use clasp_core::{
    AnnounceMessage, BundleMessage, Message, PublishMessage, SetMessage, SignalDefinition,
    SignalMeta, SignalType, Value,
};
use opcua_pubsub::{DiscoveryRequest, Reassembler};
use rumqttc::{QoS, SubscribeFilter};
use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tracing::debug;

use super::receive::{self, Heard};
use super::sets::{Key, Out, Sets};
use super::settings::{Settings, Transport};
use super::socket;
use crate::engine::status::Status;
use crate::mqtt::link::{self, Incoming};
use crate::mqtt::Connection;

/// How long data from a writer whose metadata is not known waits for it
/// before its fields are named by number.
const METADATA_WAIT: Duration = Duration::from_secs(2);
/// How often a writer's metadata is asked for again while its data waits
/// for it, so one lost request or answer does not leave it unnamed.
const ASK_SOON: Duration = Duration::from_millis(400);
/// How often a writer's metadata is asked for again once its fields are
/// named by number; when it comes, they are named.
const ASK_EVERY: Duration = Duration::from_secs(10);
const TICK: Duration = Duration::from_millis(500);

/// A writer whose metadata is awaited.
struct Waiting {
    first: Instant,
    asked: Option<Instant>,
    /// Its fields are RawData, which cannot be read without metadata.
    raw: bool,
    from: Option<SocketAddr>,
}

pub(super) struct Gateway {
    settings: Arc<Settings>,
    events: mpsc::Sender<BridgeEvent>,
    status: Status,
    sets: Sets,
    waiting: HashMap<Key, Waiting>,
    pending: Vec<Message>,
    chunks: Reassembler,
    undecodable: u64,
    unsupported: u64,
}

impl Gateway {
    pub(super) fn new(settings: Arc<Settings>, events: mpsc::Sender<BridgeEvent>) -> Gateway {
        let known = settings
            .datasets
            .iter()
            .map(|((p, w), k)| (Key::new(p.clone(), *w), k.clone()))
            .collect();
        Gateway {
            status: Status::unpolled(settings.target(), 0),
            sets: Sets::new(&settings.namespace, settings.stale_after, known),
            settings,
            events,
            waiting: HashMap::new(),
            pending: Vec::new(),
            chunks: Reassembler::default(),
            undecodable: 0,
            unsupported: 0,
        }
    }

    pub(super) async fn run(mut self, mut inbox: mpsc::Receiver<(String, Value)>) {
        self.flush().await;
        match self.settings.transport.clone() {
            Transport::Udp { at, interface } => self.udp(at, interface, &mut inbox).await,
            Transport::Mqtt { connection, topics } => {
                self.mqtt(&connection, &topics, &mut inbox).await
            }
        }
        self.status.set("stopped", None);
        self.flush().await;
    }

    async fn udp(
        &mut self,
        at: SocketAddr,
        interface: Option<Ipv4Addr>,
        inbox: &mut mpsc::Receiver<(String, Value)>,
    ) {
        let mut wait = Duration::from_secs(1);
        loop {
            let (socket, mut group) = match socket::listen(at, interface) {
                Ok(listening) => listening,
                Err(e) => {
                    self.status.errors += 1;
                    self.status
                        .set("down", Some(format!("cannot listen on {at}: {e}")));
                    self.flush().await;
                    tokio::select! {
                        write = inbox.recv() => match write {
                            Some((address, value)) => self.refuse(&address, &value),
                            None => return,
                        },
                        _ = tokio::time::sleep(wait) => {}
                    }
                    wait = (wait * 2).min(Duration::from_secs(30));
                    continue;
                }
            };
            self.status.set("up", None);
            self.flush().await;
            let mut buf = vec![0u8; 65536];
            let mut tick = tokio::time::interval(TICK);
            loop {
                tokio::select! {
                    got = socket.recv_from(&mut buf) => match got {
                        Ok((n, from)) => {
                            let heard = receive::uadp(&buf[..n], &from.ip().to_string(), &self.sets.known, &mut self.chunks);
                            self.hear(heard, Some(from), self.settings.discovery);
                        }
                        // An ICMP error from an earlier send, on some systems.
                        Err(e) => debug!("{}: {e}", self.status.target),
                    },
                    write = inbox.recv() => match write {
                        Some((address, value)) => self.refuse(&address, &value),
                        None => return,
                    },
                    _ = tick.tick() => {
                        self.sets.check(Instant::now());
                        self.chunks.expire(Instant::now());
                        if let Some(group) = group.as_mut() {
                            group.check(&socket);
                        }
                    }
                }
                for (to, via, ids) in self.asks(at, group.as_ref()) {
                    let ask = DiscoveryRequest::metadata(ids).into_message();
                    if let Ok(bytes) = ask.encode() {
                        if let Some(via) = via {
                            let _ = socket2::SockRef::from(&socket).set_multicast_if_v4(&via);
                        }
                        let _ = socket.send_to(&bytes, to).await;
                    }
                }
                self.flush().await;
            }
        }
    }

    async fn mqtt(
        &mut self,
        connection: &Connection,
        topics: &[String],
        inbox: &mut mpsc::Receiver<(String, Value)>,
    ) {
        let options = match connection.mqtt_options() {
            Ok(o) => o,
            Err(e) => {
                self.status.set("down", Some(e.to_string()));
                self.flush().await;
                while let Some((address, value)) = inbox.recv().await {
                    self.refuse(&address, &value);
                    self.flush().await;
                }
                return;
            }
        };
        let (client, mut incoming, mut task) = link::open(options, connection.broker_url());
        let mut tick = tokio::time::interval(TICK);
        loop {
            tokio::select! {
                said = incoming.recv() => match said {
                    Some(Incoming::Up) => {
                        self.status.set("up", None);
                        let filters = topics.iter().map(|t| SubscribeFilter::new(t.clone(), QoS::AtMostOnce));
                        if let Err(e) = client.try_subscribe_many(filters) {
                            self.status.set("down", Some(format!("cannot subscribe: {e}")));
                        }
                    }
                    Some(Incoming::Down(why)) => self.status.set("down", Some(why)),
                    Some(Incoming::Message(topic, payload)) => {
                        let publisher = receive::topic_publisher(&topic).unwrap_or_else(|| "unknown".into());
                        let heard = if receive::is_json(&payload) {
                            receive::json(&payload, &publisher)
                        } else {
                            receive::uadp(&payload, &publisher, &self.sets.known, &mut self.chunks)
                        };
                        self.hear(heard, None, false);
                    }
                    None => break,
                },
                write = inbox.recv() => match write {
                    Some((address, value)) => self.refuse(&address, &value),
                    None => break,
                },
                _ = tick.tick() => {
                    self.sets.check(Instant::now());
                    self.chunks.expire(Instant::now());
                }
            }
            self.flush().await;
        }
        let _ = client.try_disconnect();
        drop(incoming);
        if tokio::time::timeout(Duration::from_secs(2), &mut task)
            .await
            .is_err()
        {
            task.abort();
        }
    }

    /// Take what a message said. `can_ask`: a writer whose metadata is
    /// not known can be asked for it, so its data waits a moment.
    fn hear(&mut self, heard: Vec<Heard>, from: Option<SocketAddr>, can_ask: bool) {
        let now = Instant::now();
        for h in heard {
            match h {
                Heard::Bad(why) => {
                    self.undecodable += 1;
                    debug!("{}: {why}", self.status.target);
                }
                Heard::Unsupported(what) => {
                    self.unsupported += 1;
                    debug!("{}: a {what} message, not read", self.status.target);
                }
                Heard::Metadata(key, known) => {
                    if !self.settings.takes(&key.publisher) {
                        continue;
                    }
                    self.waiting.remove(&key);
                    self.sets.describe(key, known);
                }
                Heard::Waiting(key) => {
                    if !self.settings.takes(&key.publisher) {
                        continue;
                    }
                    let w = self.waiting.entry(key).or_insert(Waiting {
                        first: now,
                        asked: None,
                        raw: true,
                        from,
                    });
                    w.raw = true;
                }
                Heard::Sample(key, sample) => {
                    if !self.settings.takes(&key.publisher) {
                        continue;
                    }
                    let new = !self.sets.writers.contains_key(&key)
                        && !self.sets.known.contains_key(&key);
                    if new && can_ask {
                        let w = self.waiting.entry(key.clone()).or_insert(Waiting {
                            first: now,
                            asked: None,
                            raw: false,
                            from,
                        });
                        if now.duration_since(w.first) < METADATA_WAIT {
                            continue;
                        }
                        // Its fields go by number now; it is still asked.
                    }
                    self.sets.take(&key, sample, now);
                }
            }
        }
    }

    /// The metadata requests due: to the group when listening on one, on
    /// the network the writer was heard on, or to the socket the data came
    /// from otherwise.
    fn asks(
        &mut self,
        at: SocketAddr,
        group: Option<&socket::Group>,
    ) -> Vec<(SocketAddr, Option<Ipv4Addr>, Vec<u16>)> {
        if !self.settings.discovery {
            return Vec::new();
        }
        let now = Instant::now();
        let mut out: HashMap<(SocketAddr, Option<Ipv4Addr>), Vec<u16>> = HashMap::new();
        for (key, w) in &mut self.waiting {
            let every = if !w.raw && now.duration_since(w.first) < METADATA_WAIT {
                ASK_SOON
            } else {
                ASK_EVERY
            };
            if w.asked.is_some_and(|t| now.duration_since(t) < every) {
                continue;
            }
            let Ok(id) = key.writer.parse::<u16>() else {
                continue;
            };
            let to = if at.ip().is_multicast() {
                let via = group.and_then(|g| w.from.and_then(|f| g.via(f.ip())));
                (at, via)
            } else if let Some(from) = w.from {
                (from, None)
            } else {
                continue;
            };
            w.asked = Some(now);
            out.entry(to).or_default().push(id);
        }
        out.into_iter()
            .map(|((to, via), mut ids)| {
                ids.sort_unstable();
                ids.dedup();
                (to, via, ids)
            })
            .collect()
    }

    /// A write: a subscriber has none, so it is refused and the value put
    /// back.
    fn refuse(&mut self, address: &str, value: &Value) {
        let back = self
            .sets
            .writers
            .values()
            .flat_map(|w| &w.fields)
            .find(|f| f.address == address)
            .map(|f| f.last.clone().unwrap_or(Value::Null));
        let Some(back) = back else {
            return;
        };
        let point = address
            .strip_prefix(self.settings.namespace.as_str())
            .map_or(address, |a| a.trim_start_matches('/'));
        self.status.wrote(
            point,
            value,
            Some(
                "OPC UA PubSub is read here: a publisher takes no writes from a subscriber".into(),
            ),
        );
        self.set(address.to_string(), back);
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
        let (bad, doubtful) = self.sets.counts();
        self.status.points = self.sets.fields();
        self.status.bad = bad;
        self.status.doubtful = doubtful;
        let waiting = self.waiting.values().filter(|w| w.raw).count();
        self.status.extra = vec![
            ("publishers", Value::Int(self.sets.publishers() as i64)),
            ("datasets", Value::Int(self.sets.writers.len() as i64)),
            ("waiting", Value::Int(waiting as i64)),
        ];
        self.status.counters = vec![
            ("messages", Value::Int(self.sets.messages as i64)),
            ("lost", Value::Int(self.sets.lost as i64)),
            ("late", Value::Int(self.sets.late as i64)),
            ("undecodable", Value::Int(self.undecodable as i64)),
            ("unsupported", Value::Int(self.unsupported as i64)),
        ];
        if std::mem::take(&mut self.sets.announce) {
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
        for out in std::mem::take(&mut self.sets.out) {
            match out {
                Out::Set(address, value) => self.set(address, value),
                Out::Event(address, value) => self.pending.push(event(address, value)),
            }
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
        let _ = self
            .events
            .send(BridgeEvent::ToClasp(Box::new(message)))
            .await;
    }

    fn announcement(&self) -> AnnounceMessage {
        let mut signals: Vec<SignalDefinition> = Vec::new();
        for (key, writer) in &self.sets.writers {
            for field in &writer.fields {
                let description = field.description.clone().unwrap_or_else(|| {
                    format!("{} of {} {}", field.name, key.publisher, key.writer)
                });
                signals.push(SignalDefinition {
                    address: field.address.clone(),
                    signal_type: SignalType::Param,
                    datatype: field.datatype.map(str::to_string),
                    access: Some("r".into()),
                    meta: Some(SignalMeta {
                        unit: field.unit.clone(),
                        range: None,
                        default: None,
                        description: Some(description),
                    }),
                });
            }
        }
        signals.sort_by(|a, b| a.address.cmp(&b.address));
        let text = |s: String| Value::String(s);
        AnnounceMessage {
            namespace: self.settings.namespace.clone(),
            signals,
            meta: Some(HashMap::from([
                ("protocol".to_string(), text("opcua-pubsub".into())),
                ("target".to_string(), text(self.settings.target())),
                (
                    "status".to_string(),
                    text(format!("{}/_status", self.settings.namespace)),
                ),
            ])),
        }
    }
}

fn event(address: String, value: Value) -> Message {
    Message::Publish(PublishMessage {
        address,
        signal: Some(SignalType::Event),
        value: Some(value),
        payload: None,
        samples: None,
        rate: None,
        id: None,
        phase: None,
        timestamp: None,
        timeline: None,
    })
}
