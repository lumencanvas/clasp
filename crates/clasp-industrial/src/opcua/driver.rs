//! The OPC UA driver: a session per connect, a subscription per poll
//! group, and the session's events watched so a lost server is noticed.
//!
//! The library's own reconnecting is off: the gateway reconnects, with
//! its waits and status, and a fresh session makes the subscriptions again.

use async_trait::async_trait;
use clasp_core::Value;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;
use ua::client::{Client, DataChangeCallback, Session};
use ua::types::{
    AttributeId, DataChangeFilter, DataChangeTrigger, DataValue, DeadbandType, ExtensionObject,
    MonitoredItemCreateRequest, NodeId, ReadValueId, TimestampsToReturn, Variant, WriteValue,
};

use super::session::{self, build_client, classify, Live};
use super::source::{parse, Source};
use super::trust::Complaint;
use super::value::{name, reading, to_variant, type_of};
use super::Settings;
use crate::config::Device;
use crate::datatype::Kind;
use crate::driver::{Driver, DriverError, Reading};

/// A point as the driver keeps it.
struct Spot {
    source: Source,
    /// Its node on this server; for a source naming its namespace by URI,
    /// found at connect.
    node: Option<NodeId>,
    /// Why it has no node: the server has no such namespace.
    missing: Option<String>,
    kind: Option<Kind>,
    readable: bool,
    writable: bool,
    group: usize,
    /// The deadband the server is asked to keep, in the node's own units:
    /// the point's, undone from its scale. None sends every change.
    deadband: Option<f64>,
    /// The node's data type, read at connect for a writable point.
    data_type: Option<NodeId>,
    /// The built-in type of the last value seen.
    seen: Option<u32>,
}

enum Event {
    Change(usize, Reading, Option<u32>),
    Lost(String),
}

/// An OPC UA client for the gateway.
pub struct OpcUaDriver {
    settings: Settings,
    spots: Vec<Spot>,
    intervals: Vec<Duration>,
    client: Option<Client>,
    live: Option<Live>,
    events: mpsc::UnboundedReceiver<Event>,
    complaint: Complaint,
}

fn closed() -> mpsc::UnboundedReceiver<Event> {
    mpsc::unbounded_channel().1
}

impl OpcUaDriver {
    /// A driver for `device`'s points, each source a node id.
    pub fn new(settings: Settings, device: &Device) -> Result<OpcUaDriver, String> {
        let spots = device
            .points
            .iter()
            .map(|p| {
                let source = parse(&p.source).map_err(|e| format!("point {:?}: {e}", p.name))?;
                Ok(Spot {
                    node: source.uri.is_none().then(|| source.node.clone()),
                    source,
                    missing: None,
                    kind: p.kind,
                    readable: p.access.readable(),
                    writable: p.access.writable(),
                    group: p.group,
                    deadband: raw_deadband(p),
                    data_type: None,
                    seen: None,
                })
            })
            .collect::<Result<_, String>>()?;
        Ok(OpcUaDriver {
            settings,
            spots,
            intervals: device.groups.iter().map(|g| g.interval).collect(),
            client: None,
            live: None,
            events: closed(),
            complaint: Complaint::default(),
        })
    }

    fn session(&self) -> Result<Arc<Session>, DriverError> {
        self.live
            .as_ref()
            .map(|live| Arc::clone(&live.session))
            .ok_or_else(|| DriverError::Link("not connected".into()))
    }

    async fn open(&mut self) -> Result<(), DriverError> {
        if self.client.is_none() {
            let client =
                build_client(&self.settings, &self.complaint).map_err(DriverError::Link)?;
            self.client = Some(client);
        }
        let client = self.client.as_mut().expect("the client was just built");
        let (sender, events) = mpsc::unbounded_channel();
        self.events = events;
        let lost = sender.clone();
        let on_lost: session::OnLost = Box::new(move |why| {
            let _ = lost.send(Event::Lost(why));
        });
        let live = session::open(client, &self.settings, &self.complaint, on_lost)
            .await
            .map_err(DriverError::Link)?;
        let session = Arc::clone(&live.session);
        self.live = Some(live);
        self.namespaces(&session, &sender).await?;
        self.data_types(&session).await?;
        self.subscribe(&session, &sender).await
    }

    /// Find the nodes of sources that name their namespace by URI.
    async fn namespaces(
        &mut self,
        session: &Session,
        sender: &mpsc::UnboundedSender<Event>,
    ) -> Result<(), DriverError> {
        if self.spots.iter().all(|s| s.source.uri.is_none()) {
            return Ok(());
        }
        let table = session.read_namespace_array().await.map_err(classify)?;
        for (index, spot) in self.spots.iter_mut().enumerate() {
            let Some(uri) = &spot.source.uri else {
                continue;
            };
            match table.get_index(uri) {
                Some(namespace) => {
                    let mut node = spot.source.node.clone();
                    node.namespace = namespace;
                    spot.node = Some(node);
                    spot.missing = None;
                }
                None => {
                    let why = format!("the server has no namespace {uri}");
                    spot.node = None;
                    spot.missing = Some(why.clone());
                    if spot.readable {
                        let _ = sender.send(Event::Change(index, Reading::Bad(why), None));
                    }
                }
            }
        }
        Ok(())
    }

    /// Read the data type of each writable node, to write values as it.
    async fn data_types(&mut self, session: &Session) -> Result<(), DriverError> {
        let wanted: Vec<(usize, NodeId)> = self
            .spots
            .iter()
            .enumerate()
            .filter(|(_, s)| s.writable)
            .filter_map(|(i, s)| Some((i, s.node.clone()?)))
            .collect();
        if wanted.is_empty() {
            return Ok(());
        }
        let reads: Vec<ReadValueId> = wanted
            .iter()
            .map(|(_, node)| ReadValueId {
                node_id: node.clone(),
                attribute_id: AttributeId::DataType as u32,
                ..Default::default()
            })
            .collect();
        let types = session
            .read(&reads, TimestampsToReturn::Neither, 0.0)
            .await
            .map_err(classify)?;
        for ((index, _), data) in wanted.iter().zip(types) {
            self.spots[*index].data_type = match data.value {
                Some(Variant::NodeId(id)) => Some(*id),
                _ => None,
            };
        }
        Ok(())
    }

    /// A subscription for each poll group, publishing at its interval.
    async fn subscribe(
        &mut self,
        session: &Session,
        sender: &mpsc::UnboundedSender<Event>,
    ) -> Result<(), DriverError> {
        for (group, interval) in self.intervals.iter().enumerate() {
            let members: Vec<(usize, NodeId)> = self
                .spots
                .iter()
                .enumerate()
                .filter(|(_, s)| s.readable && s.group == group)
                .filter_map(|(i, s)| Some((i, s.node.clone()?)))
                .collect();
            if members.is_empty() {
                continue;
            }
            let ms = interval.as_millis().clamp(1, u128::from(u32::MAX)) as u32;
            // A keep alive about every 10 s, at least every third interval.
            let keep_alive = (10_000 / ms).clamp(3, 1000);
            let changes = sender.clone();
            let callback = DataChangeCallback::new(move |data: DataValue, item| {
                let Some(index) = (item.client_handle() as usize).checked_sub(1) else {
                    return;
                };
                let seen = data.value.as_ref().and_then(type_of);
                let _ = changes.send(Event::Change(index, reading(&data), seen));
            });
            let subscription = session
                .create_subscription(*interval, keep_alive * 3, keep_alive, 0, 0, true, callback)
                .await
                .map_err(classify)?;
            let item = |index: usize, node: &NodeId, filtered: bool| {
                let mut request: MonitoredItemCreateRequest = node.clone().into();
                let p = &mut request.requested_parameters;
                p.client_handle = index as u32 + 1;
                p.sampling_interval = f64::from(ms);
                p.queue_size = 1;
                p.discard_oldest = true;
                if let Some(deadband) = self.spots[index].deadband.filter(|_| filtered) {
                    p.filter = ExtensionObject::from_message(DataChangeFilter {
                        trigger: DataChangeTrigger::StatusValue,
                        deadband_type: DeadbandType::Absolute as u32,
                        // The server sends changes bigger than its deadband;
                        // the point's is "this big or bigger", so the
                        // server's is a hair smaller and the gateway decides.
                        deadband_value: deadband * (1.0 - 1e-9),
                    });
                }
                request
            };
            let items = members
                .iter()
                .map(|(index, node)| item(*index, node, true))
                .collect();
            let created = session
                .create_monitored_items(subscription, TimestampsToReturn::Both, items)
                .await
                .map_err(classify)?;
            // A node that takes no deadband (text, a server without
            // them) is watched again without one; the gateway keeps it.
            let mut again = Vec::new();
            for ((index, node), made) in members.iter().zip(created) {
                let status = made.result.status_code;
                if status.is_good() {
                    continue;
                }
                if self.spots[*index].deadband.is_some() && refuses_filter(&name(status)) {
                    again.push((*index, node.clone()));
                } else {
                    let _ = sender.send(Event::Change(*index, Reading::Bad(name(status)), None));
                }
            }
            if !again.is_empty() {
                let items = again
                    .iter()
                    .map(|(index, node)| item(*index, node, false))
                    .collect();
                let created = session
                    .create_monitored_items(subscription, TimestampsToReturn::Both, items)
                    .await
                    .map_err(classify)?;
                for ((index, _), made) in again.iter().zip(created) {
                    let status = made.result.status_code;
                    if !status.is_good() {
                        let _ =
                            sender.send(Event::Change(*index, Reading::Bad(name(status)), None));
                    }
                }
            }
        }
        Ok(())
    }

    fn take(&mut self, event: Event, out: &mut Vec<(usize, Reading)>) -> Result<(), DriverError> {
        match event {
            Event::Change(index, reading, seen) => {
                if let Some(spot) = self.spots.get_mut(index) {
                    spot.seen = seen.or(spot.seen);
                    out.push((index, reading));
                }
                Ok(())
            }
            Event::Lost(why) => Err(DriverError::Link(why)),
        }
    }
}

/// The point's deadband in the node's own units, for the server to keep.
fn raw_deadband(point: &crate::point::Point) -> Option<f64> {
    if point.deadband <= 0.0 {
        return None;
    }
    let gain = point.scale.as_ref().map_or(1.0, |s| s.gain.abs());
    (gain > 0.0 && gain.is_finite()).then_some(point.deadband / gain)
}

/// Statuses a server answers a deadband it will not keep with.
fn refuses_filter(status: &str) -> bool {
    matches!(
        status,
        "BadFilterNotAllowed"
            | "BadMonitoredItemFilterUnsupported"
            | "BadMonitoredItemFilterInvalid"
            | "BadDeadbandFilterInvalid"
    )
}

#[async_trait]
impl Driver for OpcUaDriver {
    fn describe(&self) -> String {
        let s = &self.settings;
        if s.policy == ua::crypto::SecurityPolicy::None {
            format!("opcua {}", s.url)
        } else {
            format!(
                "opcua {} {} {}",
                s.url,
                super::policy_name(s.policy),
                s.mode
            )
        }
    }

    async fn connect(&mut self) -> Result<(), DriverError> {
        self.disconnect().await;
        let limit = (self.settings.timeout * 3).max(Duration::from_secs(5));
        match tokio::time::timeout(limit, self.open()).await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(e)) => {
                self.disconnect().await;
                Err(e)
            }
            Err(_) => {
                self.disconnect().await;
                Err(DriverError::Link(format!(
                    "{} did not answer in {} ms",
                    self.settings.url,
                    limit.as_millis()
                )))
            }
        }
    }

    async fn disconnect(&mut self) {
        if let Some(live) = self.live.take() {
            live.close().await;
        }
        self.events = closed();
    }

    fn pushes(&self) -> bool {
        true
    }

    async fn poll(
        &mut self,
        group: usize,
        out: &mut Vec<(usize, Reading)>,
    ) -> Result<(), DriverError> {
        let session = self.session()?;
        let members: Vec<(usize, NodeId)> = self
            .spots
            .iter()
            .enumerate()
            .filter(|(_, s)| s.readable && s.group == group)
            .filter_map(|(i, s)| Some((i, s.node.clone()?)))
            .collect();
        let reads: Vec<ReadValueId> = members
            .iter()
            .map(|(_, node)| ReadValueId {
                node_id: node.clone(),
                attribute_id: AttributeId::Value as u32,
                ..Default::default()
            })
            .collect();
        if reads.is_empty() {
            return Ok(());
        }
        let values = session
            .read(&reads, TimestampsToReturn::Neither, 0.0)
            .await
            .map_err(classify)?;
        for ((index, _), data) in members.iter().zip(values) {
            let spot = &mut self.spots[*index];
            spot.seen = data.value.as_ref().and_then(type_of).or(spot.seen);
            out.push((*index, reading(&data)));
        }
        Ok(())
    }

    async fn changes(&mut self, out: &mut Vec<(usize, Reading)>) -> Result<(), DriverError> {
        let Some(first) = self.events.recv().await else {
            return Err(DriverError::Link("the session ended".into()));
        };
        self.take(first, out)?;
        while let Ok(next) = self.events.try_recv() {
            self.take(next, out)?;
        }
        Ok(())
    }

    async fn write(&mut self, index: usize, raw: &Value) -> Result<(), DriverError> {
        let spot = self
            .spots
            .get(index)
            .ok_or_else(|| DriverError::Device("no such point".into()))?;
        let Some(node) = spot.node.clone() else {
            return Err(DriverError::Device(
                spot.missing
                    .clone()
                    .unwrap_or_else(|| "its node is not found yet".into()),
            ));
        };
        let variant = to_variant(raw, spot.data_type.as_ref(), spot.seen, spot.kind)
            .map_err(DriverError::Device)?;
        let session = self.session()?;
        let request = WriteValue {
            node_id: node,
            attribute_id: AttributeId::Value as u32,
            value: DataValue {
                value: Some(variant),
                ..Default::default()
            },
            ..Default::default()
        };
        let results = session.write(&[request]).await.map_err(classify)?;
        match results.first() {
            Some(status) if status.is_good() => Ok(()),
            Some(status) => Err(DriverError::Device(name(*status))),
            None => Err(DriverError::Device(
                "the server did not answer the write".into(),
            )),
        }
    }
}
