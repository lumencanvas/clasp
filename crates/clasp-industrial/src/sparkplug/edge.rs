//! The Sparkplug edge node as a CLASP bridge: the params under its
//! namespace go out as the metrics of one node.
//!
//! A param's name under the namespace is its metric name (`line1/temp` for
//! `/edge/line1/temp`), born with a type from its value (see [`kind`]). The
//! first birth waits for the values the router holds; a new param, or one
//! whose type widens, makes the node born again, a few together. Changes go
//! out as DATA. A host's command to a metric writes the router, when
//! `writes` is on, and the new value goes back out as DATA: the router does
//! not send a bridge its own writes.

use async_trait::async_trait;
use clasp_bridge::{Bridge, BridgeConfig, BridgeError, BridgeEvent, Result};
use clasp_core::{BundleMessage, Message, SetMessage, Value};
use srad_eon::{EoN, EoNBuilder, MetricPublisher, NodeHandle};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{self, UnboundedReceiver};
use tokio::task::JoinHandle;
use tracing::{debug, info, warn};

use super::mqtt::{self, Link};
use super::EdgeSettings;
use crate::engine::status::{served_status, Status};

mod book;
mod kind;

use book::{lock, Book, Change, Metrics, Wrote};

/// The first birth waits until the router's values stop coming for this
/// long, and no longer than `SETTLE_AT_MOST` from the start.
const SETTLE: Duration = Duration::from_millis(300);
const SETTLE_AT_MOST: Duration = Duration::from_secs(3);
/// New metrics wait this long to be born together, and the node is born
/// again at most once in `REBIRTH_EVERY`.
const GATHER: Duration = Duration::from_millis(500);
const REBIRTH_EVERY: Duration = Duration::from_secs(2);

/// Metric names srad keeps for itself.
const RESERVED: &[&str] = &["bdSeq", "Node Control/Rebirth"];

/// The Sparkplug edge node.
pub struct SparkplugEdge {
    config: BridgeConfig,
    settings: Arc<EdgeSettings>,
    values: Option<mpsc::Sender<(String, Value)>>,
    task: Option<JoinHandle<()>>,
}

impl SparkplugEdge {
    pub fn new(name: &str, settings: EdgeSettings) -> SparkplugEdge {
        SparkplugEdge {
            config: BridgeConfig {
                name: name.to_string(),
                protocol: "sparkplug-edge".to_string(),
                bidirectional: true,
                options: HashMap::new(),
            },
            settings: Arc::new(settings),
            values: None,
            task: None,
        }
    }

    pub fn settings(&self) -> &EdgeSettings {
        &self.settings
    }
}

#[async_trait]
impl Bridge for SparkplugEdge {
    fn config(&self) -> &BridgeConfig {
        &self.config
    }

    async fn start(&mut self) -> Result<mpsc::Receiver<BridgeEvent>> {
        if self.is_running() {
            return Err(BridgeError::Other("already running".into()));
        }
        let settings = Arc::clone(&self.settings);
        let (links, link_inbox) = mpsc::unbounded_channel();
        let (wrote, wrote_inbox) = mpsc::unbounded_channel();
        let (event_loop, client) = mqtt::connect(
            settings.connection.mqtt_options()?,
            settings.broker_url(),
            links,
        );
        let book = Arc::new(Mutex::new(Book {
            read_only: !settings.writes,
            ..Book::default()
        }));
        let metrics = Metrics {
            book: Arc::clone(&book),
            wrote,
        };
        let mut builder = EoNBuilder::new(event_loop, client)
            .with_group_id(settings.group.clone())
            .with_node_id(settings.node.clone())
            .with_metric_manager(metrics);
        if let Some(host) = &settings.primary_host {
            builder = builder.with_primary_host_id(host.clone());
        }
        let (eon, node) = builder.build().map_err(BridgeError::Other)?;
        let (events, receiver) = mpsc::channel(256);
        let (values, inbox) = mpsc::channel(1024);
        let status_at = served_status(&settings.namespace, "sparkplug-edge", &self.config.name);
        let edge = Edge::new(settings, status_at, events, book, node);
        self.values = Some(values);
        self.task = Some(tokio::spawn(edge.run(inbox, link_inbox, wrote_inbox, eon)));
        Ok(receiver)
    }

    async fn stop(&mut self) -> Result<()> {
        self.values = None;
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
            _ => return Ok(()),
        };
        let Some(values) = &self.values else {
            return Err(BridgeError::Send("the edge node is not running".into()));
        };
        values
            .send((address, value))
            .await
            .map_err(|_| BridgeError::Send("the edge node has stopped".into()))
    }

    fn is_running(&self) -> bool {
        self.task.as_ref().is_some_and(|t| !t.is_finished())
    }

    fn namespace(&self) -> &str {
        &self.settings.namespace
    }
}

/// What runs while the edge node does.
struct Edge {
    settings: Arc<EdgeSettings>,
    events: mpsc::Sender<BridgeEvent>,
    book: Arc<Mutex<Book>>,
    node: NodeHandle,
    status: Status,
    /// Where the edge node says its own status.
    status_at: String,
    /// srad's node runs (and is born when the broker answers).
    started: bool,
    /// When srad's node starts: once the router's values settle.
    birth_at: Instant,
    settle_by: Instant,
    rebirth_at: Option<Instant>,
    last_rebirth: Option<Instant>,
    /// Values for the router: written by a host, and the status.
    pending: Vec<(String, Value)>,
}

impl Edge {
    fn new(
        settings: Arc<EdgeSettings>,
        status_at: String,
        events: mpsc::Sender<BridgeEvent>,
        book: Arc<Mutex<Book>>,
        node: NodeHandle,
    ) -> Edge {
        let now = Instant::now();
        let status = Status::unpolled(settings.target(), 0);
        Edge {
            settings,
            events,
            book,
            node,
            status,
            status_at,
            started: false,
            birth_at: now + SETTLE,
            settle_by: now + SETTLE_AT_MOST,
            rebirth_at: None,
            last_rebirth: None,
            pending: Vec::new(),
        }
    }

    async fn run(
        mut self,
        mut inbox: mpsc::Receiver<(String, Value)>,
        mut links: UnboundedReceiver<Link>,
        mut wrote: UnboundedReceiver<Wrote>,
        eon: EoN,
    ) {
        let mut eon = Some(eon);
        let mut eon_task = None;
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        self.flush().await;
        loop {
            let wake = tokio::time::Instant::from_std(self.wake());
            tokio::select! {
                value = inbox.recv() => match value {
                    Some((address, value)) => {
                        self.take(&address, value);
                        // Take what else has come, so a burst goes out together.
                        for _ in 0..1024 {
                            let Ok((address, value)) = inbox.try_recv() else { break };
                            self.take(&address, value);
                        }
                    }
                    None => break,
                },
                Some(link) = links.recv() => self.link(link),
                Some(w) = wrote.recv() => self.wrote(w),
                _ = tokio::time::sleep_until(wake) => {}
                _ = tick.tick() => {}
            }
            let now = Instant::now();
            if !self.started && now >= self.birth_at {
                self.started = true;
                eon_task = eon.take().map(|eon| tokio::spawn(eon.run()));
            }
            if self.started && self.rebirth_at.is_some_and(|at| now >= at) {
                self.rebirth_at = None;
                self.last_rebirth = Some(now);
                self.node.rebirth();
            }
            self.flush().await;
        }
        // Publishes the NDEATH.
        self.node.cancel().await;
        if let Some(mut task) = eon_task {
            if tokio::time::timeout(Duration::from_secs(3), &mut task)
                .await
                .is_err()
            {
                task.abort();
            }
        }
        self.status.set("stopped", None);
        self.flush().await;
    }

    /// The next time something is due.
    fn wake(&self) -> Instant {
        let mut wake = Instant::now() + Duration::from_secs(3600);
        if !self.started {
            wake = wake.min(self.birth_at);
        }
        if let Some(at) = self.rebirth_at {
            wake = wake.min(at);
        }
        wake
    }

    /// A value the router delivered.
    fn take(&mut self, address: &str, value: Value) {
        let Some(name) = address
            .strip_prefix(self.settings.namespace.as_str())
            .and_then(|rest| rest.strip_prefix('/'))
        else {
            return;
        };
        // A segment starting with `_` is a bridge's own (a gateway's
        // `_status` and `_quality`, a server's status), never a metric.
        if name.is_empty()
            || name.split('/').any(|s| s.starts_with('_'))
            || RESERVED.contains(&name)
        {
            return;
        }
        if lock(&self.book).take(name, address, value) == Change::Birth {
            self.born_again();
        }
    }

    /// A metric is new or has a new type: the node is born again soon,
    /// with others that come meanwhile.
    fn born_again(&mut self) {
        let now = Instant::now();
        if !self.started {
            self.birth_at = (now + SETTLE).min(self.settle_by);
            return;
        }
        if self.rebirth_at.is_none() {
            let soonest = self.last_rebirth.map_or(now, |at| at + REBIRTH_EVERY);
            self.rebirth_at = Some((now + GATHER).max(soonest));
        }
    }

    fn link(&mut self, link: Link) {
        match link {
            Link::Up => self.status.set("up", None),
            Link::Down(why) => self.status.set("down", Some(why)),
        }
    }

    /// A host's command to a metric.
    fn wrote(&mut self, w: Wrote) {
        let target = self.settings.target();
        let outcome = (|| {
            let name = w.name.ok_or("the node has no metric with that alias")?;
            if !self.settings.writes {
                return Err("writes are off".to_string());
            }
            let mut book = lock(&self.book);
            let entry = book
                .entries
                .get_mut(&name)
                .ok_or("the node has no such metric")?;
            let value = entry.kind.decode(&entry.value, w.value)?;
            entry.value = value.clone();
            entry.version += 1;
            Ok((name, entry.address.clone(), value))
        })();
        match outcome {
            Ok((name, address, value)) => {
                info!("{target}: a host wrote {name} = {value:?}");
                self.status.wrote(&name, &value, None);
                self.pending.push((address, value));
            }
            Err(why) => {
                warn!("{target}: a host's write to {} refused: {why}", w.what);
                self.status.wrote(&w.what, &Value::Null, Some(why));
            }
        }
    }

    /// Send the changes the network does not have as DATA, and what waits
    /// for the router.
    async fn flush(&mut self) {
        if self.started {
            let (metrics, versions) = lock(&self.book).data();
            if !metrics.is_empty() {
                // Not the waiting publish: while the broker is away it would
                // hold this loop up. What is not sent goes at the next pass,
                // or in the birth.
                match self.node.try_publish_metrics_unsorted(metrics).await {
                    Ok(()) => lock(&self.book).sent(versions),
                    Err(e) => debug!("{}: DATA waits: {e}", self.settings.target()),
                }
            }
        }
        {
            let book = lock(&self.book);
            self.status.points = book.entries.len();
            self.status.extra = vec![
                (
                    "node",
                    Value::String(format!("{}/{}", self.settings.group, self.settings.node)),
                ),
                ("births", Value::Int(book.births as i64)),
            ];
        }
        if let Some(status) = self.status.due(Instant::now()) {
            self.pending.push((self.status_at.clone(), status));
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
        if self
            .events
            .send(BridgeEvent::ToClasp(Box::new(message)))
            .await
            .is_err()
        {
            debug!(
                "{}: nobody takes the edge node's events",
                self.settings.target()
            );
        }
    }
}
