//! CANopen (CiA 301) nodes on a CAN bus, through the same adapters as the
//! CAN gateway, with the gateway as the bus's SDO client.
//!
//! A point is an object of a node's dictionary, `5 6041` or `5 6000.1`,
//! or with the node's EDS file given as `eds`, the object's name. Objects
//! are read with SDO at the point's poll interval. Before its points, the
//! gateway reads what PDOs each node sends and what they carry, and an
//! object a PDO carries is taken from the PDO as it comes; when the PDO
//! has not come since the last poll (the node is not operational, or
//! sends only on change), the object is read with SDO. `5 state` is the
//! node's NMT state, from its heartbeat, and goes bad when the heartbeat
//! stops; `5 emcy` its last emergency. A write is an SDO download, and a
//! write to a node's state an NMT command.
//!
//! With `start`, the gateway puts the nodes the points name in the
//! operational state, at the start and whenever one boots; with
//! `sync_ms` it sends SYNC, for nodes whose PDOs go on SYNC. Both are
//! off unless asked: on a bus with an NMT master or a SYNC producer of its
//! own, those are its jobs.

mod browse;
mod client;
mod eds;
mod learn;
mod nmt;
mod pdo;
mod point;
mod sdo;
mod settings;
mod source;
mod value;

use async_trait::async_trait;
use clasp_core::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use tokio::time::{Duration, Instant};

use super::link::{Frame, Link};
use crate::config::Device;
use crate::driver::{Driver, DriverError, Reading};
pub use browse::browse;
use client::{Client, Fail};
pub use eds::Dictionary;
use pdo::{Mapped, Tpdo};
pub use point::CanopenSources;
use point::Pt;
pub use settings::{Settings, OPTIONS};
use source::What;
use value::DataType;

/// How long a node that did not answer is left before the gateway reads
/// its PDOs again.
const RELEARN: Duration = Duration::from_secs(10);

/// What the gateway knows of one node.
#[derive(Default)]
struct Node {
    /// Its points of state and of emergencies.
    state_points: Vec<usize>,
    emcy_points: Vec<usize>,
    /// Its NMT state, from its heartbeat.
    state: Option<u8>,
    heard: Option<Instant>,
    /// How often it says it sends its heartbeat, once read.
    heartbeat: Option<Duration>,
    /// When the gateway began to wait for its heartbeat.
    watch_from: Option<Instant>,
    lost: bool,
    /// Whether its PDOs and heartbeat time were read since it booted.
    learned: bool,
    /// When reading them last failed for want of an answer.
    tried: Option<Instant>,
    /// It booted, and `start` is on: start it.
    start_due: bool,
}

impl Node {
    /// When its heartbeat is late enough that the node is gone.
    fn deadline(&self) -> Option<Instant> {
        let period = self.heartbeat?;
        if self.lost || self.state_points.is_empty() {
            return None;
        }
        let from = match (self.heard, self.watch_from) {
            (Some(a), Some(b)) => a.max(b),
            (a, b) => a.or(b)?,
        };
        Some(from + (period * 3).max(Duration::from_millis(100)))
    }
}

/// A gateway's link to the nodes of one bus.
pub struct CanopenDriver {
    settings: Settings,
    points: Vec<Pt>,
    nodes: BTreeMap<u8, Node>,
    /// Each node's PDOs, as read.
    tpdos: BTreeMap<u8, Vec<Tpdo>>,
    /// The points each PDO carries, by its COB-ID.
    pdos: HashMap<u32, Vec<(Mapped, usize)>>,
    carried: Vec<bool>,
    /// When each poll group was last read.
    polled: Vec<Option<Instant>>,
    next_sync: Option<Instant>,
    client: Option<Client>,
    refused_said: bool,
    pending: Vec<(usize, Reading)>,
}

fn not_connected() -> DriverError {
    DriverError::Link("not connected".into())
}

impl CanopenDriver {
    pub fn new(settings: Settings, device: &Device) -> Result<CanopenDriver, String> {
        let mut points = Vec::new();
        let mut nodes: BTreeMap<u8, Node> = BTreeMap::new();
        for (index, config) in device.points.iter().enumerate() {
            let (source, ty) = Pt::parse(&config.source, config.kind, &settings)?;
            let node = nodes.entry(source.node).or_default();
            let readable = config.access.readable();
            match source.what {
                What::State if readable => node.state_points.push(index),
                What::Emcy if readable => node.emcy_points.push(index),
                _ => {}
            }
            points.push(Pt {
                source,
                ty,
                readable,
                group: config.group,
                pdo_at: None,
                size: None,
            });
        }
        Ok(CanopenDriver {
            carried: vec![false; points.len()],
            polled: vec![None; device.groups.len()],
            settings,
            points,
            nodes,
            tpdos: BTreeMap::new(),
            pdos: HashMap::new(),
            next_sync: None,
            client: None,
            refused_said: false,
            pending: Vec::new(),
        })
    }

    /// Which points each PDO carries, from the PDOs read.
    fn route(&mut self) {
        self.pdos.clear();
        self.carried.iter_mut().for_each(|c| *c = false);
        for (node, tpdos) in &self.tpdos {
            for tpdo in tpdos {
                for mapped in &tpdo.objects {
                    for (i, pt) in self.points.iter().enumerate() {
                        let here = pt.source.node == *node
                            && !pt.source.sdo
                            && pt.readable
                            && pt.source.what
                                == (What::Object {
                                    index: mapped.index,
                                    sub: mapped.sub,
                                });
                        if here {
                            self.pdos.entry(tpdo.cob).or_default().push((*mapped, i));
                            self.carried[i] = true;
                        }
                    }
                }
            }
        }
    }

    /// The readings a frame heard gives.
    fn heard(&mut self, frame: &Frame, out: &mut Vec<(usize, Reading)>) {
        if frame.id.extended || frame.remote {
            return;
        }
        let now = Instant::now();
        let id = frame.id.id;
        if let Some(carried) = self.pdos.get(&id) {
            for (mapped, index) in carried {
                let pt = &mut self.points[*index];
                pt.pdo_at = Some(now);
                let reading = match pdo::take(&frame.data, mapped) {
                    Some(bytes) => match value::decode(&bytes, pdo_type(pt.ty, mapped.bits)) {
                        Ok(v) => Reading::Good(v),
                        Err(why) => Reading::Bad(why),
                    },
                    None => Reading::Bad(format!(
                        "the PDO 0x{id:03X} came with {} bytes, too few for its mapping",
                        frame.data.len()
                    )),
                };
                out.push((*index, reading));
            }
            return;
        }
        let (base, node) = (id & !0x7F, (id & 0x7F) as u8);
        let Some(n) = self.nodes.get_mut(&node).filter(|_| node > 0) else {
            return;
        };
        match base {
            nmt::HEARTBEAT => {
                let Some(&byte) = frame.data.first() else {
                    return;
                };
                let mut state = byte & 0x7F;
                if state == 0 {
                    // Booted: back to its defaults, pre-operational.
                    state = 0x7F;
                    n.learned = false;
                    n.tried = None;
                    n.start_due = self.settings.start;
                }
                n.heard = Some(now);
                let changed = n.lost || n.state != Some(state);
                n.lost = false;
                n.state = Some(state);
                if changed {
                    let name = Value::String(nmt::state_name(state));
                    for &i in &n.state_points {
                        out.push((i, Reading::Good(name.clone())));
                    }
                }
            }
            nmt::EMCY => {
                if let Some(value) = nmt::emergency(&frame.data) {
                    for &i in &n.emcy_points {
                        out.push((i, Reading::Good(value.clone())));
                    }
                }
            }
            _ => {}
        }
    }

    /// The state points of nodes whose heartbeat has stopped.
    fn check_heartbeats(&mut self, out: &mut Vec<(usize, Reading)>) {
        let now = Instant::now();
        for (id, node) in &mut self.nodes {
            let (Some(deadline), Some(period)) = (node.deadline(), node.heartbeat) else {
                continue;
            };
            if now < deadline {
                continue;
            }
            node.lost = true;
            let why = format!(
                "node {id} has sent no heartbeat for {} ms",
                (period * 3).as_millis()
            );
            for &i in &node.state_points {
                out.push((i, Reading::Bad(why.clone())));
            }
        }
    }

    /// When to stop waiting for frames: to send SYNC, or to give up on a
    /// heartbeat.
    fn wake(&self) -> Option<Instant> {
        let beat = self.nodes.values().filter_map(Node::deadline).min();
        match (self.next_sync, beat) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// Sends what is due: SYNC, and the start of nodes that booted.
    async fn send_due(&mut self) -> Result<(), DriverError> {
        let client = self.client.as_mut().ok_or_else(not_connected)?;
        for (&id, node) in &mut self.nodes {
            if node.start_due {
                node.start_due = false;
                client
                    .send(&nmt::start(id))
                    .await
                    .map_err(DriverError::Link)?;
            }
        }
        if let (Some(at), Some(every)) = (self.next_sync, self.settings.sync) {
            let now = Instant::now();
            if now >= at {
                client.send(&nmt::sync()).await.map_err(DriverError::Link)?;
                let next = at + every;
                self.next_sync = Some(if next <= now { now + every } else { next });
            }
        }
        if client.refused && !self.refused_said {
            self.refused_said = true;
            tracing::warn!(
                "{}: the adapter did not send a frame: the bus may be off",
                self.settings.describe()
            );
        }
        Ok(())
    }

    /// Read a node's PDOs and heartbeat time, as its points need.
    async fn learn(
        &mut self,
        id: u8,
        side: &mut Vec<Frame>,
        out: &mut Vec<(usize, Reading)>,
    ) -> Result<(), Fail> {
        let client = self
            .client
            .as_mut()
            .ok_or(Fail::Link("not connected".into()))?;
        let wants_pdo = self.settings.pdo
            && self.points.iter().any(|p| {
                p.source.node == id && !p.source.sdo && matches!(p.source.what, What::Object { .. })
            });
        let node = self.nodes.get(&id);
        if node.is_some_and(|n| !n.state_points.is_empty()) {
            let heartbeat = learn::heartbeat(client, id, side).await?;
            let node = self.nodes.get_mut(&id).expect("a node of the points");
            node.heartbeat = heartbeat;
            node.watch_from = Some(Instant::now());
            if heartbeat.is_none() && node.state.is_none() {
                let why = format!(
                    "node {id} sends no heartbeat (its object 1017 is 0): set its heartbeat time to have its state"
                );
                for &i in &node.state_points {
                    out.push((i, Reading::Bad(why.clone())));
                }
            }
        }
        if wants_pdo {
            let tpdos = learn::tpdos(client, id, side).await?;
            self.tpdos.insert(id, tpdos);
            self.route();
        }
        if let Some(node) = self.nodes.get_mut(&id) {
            node.learned = true;
            node.tried = None;
        }
        Ok(())
    }

    /// Read the points of node `id` in poll group `group`.
    async fn poll_node(
        &mut self,
        id: u8,
        group: usize,
        since: Option<Instant>,
        side: &mut Vec<Frame>,
        out: &mut Vec<(usize, Reading)>,
    ) -> Result<(), DriverError> {
        let node = self.nodes.get(&id).expect("a node of the points");
        let mut silent = None;
        if !node.learned && node.tried.is_none_or(|at| at.elapsed() >= RELEARN) {
            match self.learn(id, side, out).await {
                Ok(()) => {}
                Err(Fail::Link(e)) => return Err(DriverError::Link(e)),
                Err(e) => {
                    if let Some(node) = self.nodes.get_mut(&id) {
                        node.tried = Some(Instant::now());
                    }
                    if matches!(e, Fail::Silent(_)) {
                        silent = Some(self.silence(id, e.why()));
                    }
                }
            }
        }
        for index in 0..self.points.len() {
            let pt = &self.points[index];
            let What::Object { index: object, sub } = pt.source.what else {
                continue;
            };
            if pt.source.node != id || pt.group != group || !pt.readable {
                continue;
            }
            if let Some(why) = &silent {
                out.push((index, Reading::Bad(why.clone())));
                continue;
            }
            let fresh = self.carried[index]
                && matches!((pt.pdo_at, since), (Some(at), Some(since)) if at >= since);
            if fresh {
                continue;
            }
            let ty = pt.ty;
            let client = self.client.as_mut().ok_or_else(not_connected)?;
            let reading = match client.upload(id, object, sub, side).await {
                Ok(bytes) => {
                    self.points[index].size = Some(bytes.len());
                    match value::decode(&bytes, ty.unwrap_or(DataType::by_size(bytes.len()))) {
                        Ok(v) => Reading::Good(v),
                        Err(why) => Reading::Bad(why),
                    }
                }
                Err(Fail::Link(e)) => return Err(DriverError::Link(e)),
                Err(Fail::Silent(why)) => {
                    let why = self.silence(id, &why);
                    silent = Some(why.clone());
                    Reading::Bad(why)
                }
                Err(Fail::Missing(why) | Fail::Refused(why)) => Reading::Bad(why),
            };
            out.push((index, reading));
        }
        Ok(())
    }

    /// Why a node that does not answer SDO does not, as far as its
    /// heartbeat says.
    fn silence(&self, id: u8, why: &str) -> String {
        match self.nodes.get(&id).and_then(|n| n.state) {
            Some(0x04) => format!("node {id} is stopped, and a stopped node does not answer SDO"),
            _ => why.to_string(),
        }
    }
}

/// The type of a PDO-mapped object: the point's, at the mapping's
/// length for an integer, else by the mapping's length.
fn pdo_type(ty: Option<DataType>, bits: u8) -> DataType {
    match ty {
        Some(DataType::Int(_)) => DataType::Int(bits),
        Some(DataType::Uint(_)) => DataType::Uint(bits),
        Some(ty) => ty,
        None => DataType::by_bits(bits),
    }
}

#[async_trait]
impl Driver for CanopenDriver {
    fn describe(&self) -> String {
        self.settings.describe()
    }

    async fn connect(&mut self) -> Result<(), DriverError> {
        let link = tokio::time::timeout(
            self.settings.link.timeout * 2,
            Link::open(&self.settings.link),
        )
        .await
        .map_err(|_| DriverError::Link(format!("{} did not open", self.describe())))?
        .map_err(DriverError::Link)?;
        let start = self.settings.start;
        for node in self.nodes.values_mut() {
            *node = Node {
                state_points: std::mem::take(&mut node.state_points),
                emcy_points: std::mem::take(&mut node.emcy_points),
                start_due: start,
                ..Node::default()
            };
        }
        for pt in &mut self.points {
            pt.pdo_at = None;
        }
        self.polled.iter_mut().for_each(|p| *p = None);
        self.tpdos.clear();
        self.route();
        self.next_sync = self.settings.sync.map(|_| Instant::now());
        self.refused_said = false;
        self.pending.clear();
        self.client = Some(Client::new(link, self.settings.sdo_timeout));
        self.send_due().await
    }

    async fn disconnect(&mut self) {
        self.client = None;
    }

    async fn poll(
        &mut self,
        group: usize,
        out: &mut Vec<(usize, Reading)>,
    ) -> Result<(), DriverError> {
        let since = self
            .polled
            .get_mut(group)
            .and_then(|p| p.replace(Instant::now()));
        let ids: BTreeSet<u8> = self
            .points
            .iter()
            .filter(|p| p.group == group && p.readable)
            .map(|p| p.source.node)
            .collect();
        let mut side = Vec::new();
        for id in ids {
            let result = self.poll_node(id, group, since, &mut side, out).await;
            for frame in std::mem::take(&mut side) {
                self.heard(&frame, out);
            }
            result?;
        }
        Ok(())
    }

    async fn changes(&mut self, out: &mut Vec<(usize, Reading)>) -> Result<(), DriverError> {
        if !self.pending.is_empty() {
            out.append(&mut self.pending);
            return Ok(());
        }
        loop {
            self.send_due().await?;
            let wake = self.wake();
            let client = self.client.as_mut().ok_or_else(not_connected)?;
            let heard = match wake {
                Some(at) => tokio::select! {
                    heard = client.recv() => Some(heard),
                    _ = tokio::time::sleep_until(at) => None,
                },
                None => Some(client.recv().await),
            };
            match heard {
                Some(Ok(Some(frame))) => self.heard(&frame, out),
                Some(Ok(None)) | None => {}
                Some(Err(e)) => return Err(DriverError::Link(e)),
            }
            self.check_heartbeats(out);
            if !out.is_empty() {
                return Ok(());
            }
        }
    }

    async fn write(&mut self, index: usize, raw: &Value) -> Result<(), DriverError> {
        let pt = &self.points[index];
        let node = pt.source.node;
        let client = self.client.as_mut().ok_or_else(not_connected)?;
        let (object, sub) = match pt.source.what {
            What::Emcy => return Err(DriverError::Device("an emergency is read only".into())),
            What::State => {
                let command = point::nmt_command(raw).map_err(DriverError::Device)?;
                return client
                    .send(&nmt::command(command, node))
                    .await
                    .map_err(DriverError::Link);
            }
            What::Object { index, sub } => (index, sub),
        };
        let ty = pt.ty.or(pt.size.map(DataType::by_size)).ok_or_else(|| {
            DriverError::Device(format!(
                "give the point a type: {object:04X}.{sub} has not been read, so its size is not known"
            ))
        })?;
        let data = value::encode(raw, ty).map_err(DriverError::Device)?;
        let mut side = Vec::new();
        let result = client.download(node, object, sub, data, &mut side).await;
        let mut readings = Vec::new();
        for frame in &side {
            self.heard(frame, &mut readings);
        }
        self.pending.append(&mut readings);
        // Read back with SDO, not taken from a PDO that came before.
        self.points[index].pdo_at = None;
        match result {
            Ok(()) => Ok(()),
            Err(Fail::Link(e)) => Err(DriverError::Link(e)),
            Err(Fail::Silent(why)) => Err(DriverError::Device(self.silence(node, &why))),
            Err(Fail::Missing(why) | Fail::Refused(why)) => Err(DriverError::Device(why)),
        }
    }
}

#[cfg(test)]
mod tests;
