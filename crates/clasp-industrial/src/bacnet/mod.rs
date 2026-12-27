//! BACnet/IP devices (controllers, VAV boxes, meters, gateways to MS/TP),
//! on the `bacnet-client` crate.
//!
//! `bacnet` talks to the device at `host` or `host:port` (47808 unless
//! given). A point's source is an object and, after a dot, one of its
//! properties: `AV3`, `analog-value:3`, `AI1.units` (see
//! [`Source`]). With no property it is the present value,
//! typed by the object: a float for an analog object, a bool for a
//! binary one, a state number from 1 for a multi-state one. Other
//! properties are typed by the device.
//!
//! Each poll group is read with ReadPropertyMultiple, `batch` objects a
//! request, or one property a request from a device that does not take
//! it. Status_Flags are read beside each present value: a fault makes the
//! point bad, out of service or an override uncertain. With `cov` on, the
//! device sends changes of value instead, to subscriptions renewed at half
//! their `cov_lifetime_s`.
//!
//! A present value is written at `priority` (16 unless given). Writing
//! null relinquishes it, so the next priority down, or the relinquish
//! default, takes over.
//!
//! Options, beside the common ones: `device_id`, `priority`, `local_port`
//! (0: any; 47808 for a device that answers only there), `interface`,
//! `timeout_ms` (3000), `retries` (1), `batch` (20), `cov` (false),
//! `cov_lifetime_s` (300), `status_flags` (true).

mod browse;
mod read;
mod settings;
mod source;
mod value;

use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;

use async_trait::async_trait;
use bacnet_client::client::{BACnetClient, ClientConfig, CovEvent};
use bacnet_encoding::primitives::encode_property_value;
use bacnet_transport::bip::BipTransport;
use bacnet_types::constructed::{PropertyReference, ReadAccessSpecification};
use bacnet_types::enums::{AbortReason, ErrorCode, ObjectType, PropertyIdentifier, RejectReason};
use bacnet_types::error::{Error, RemoteError};
use bacnet_types::primitives::{ObjectIdentifier, PropertyValue};
use bytes::BytesMut;
use clasp_core::Value;
use tokio::sync::{broadcast, mpsc};
use tokio::task::JoinHandle;

use crate::config::Device;
use crate::datatype::Kind;
use crate::driver::{Driver, DriverError, Reading, Sources};
use crate::point::{Access, PointConfig};
pub use browse::browse;
use read::{decode, Answers};
pub use settings::{Settings, OPTIONS, PORT};
pub use source::Source;

type Client = BACnetClient<BipTransport>;

/// Each driver's own subscriber process identifier.
static NEXT_PROCESS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);

/// A point as the driver keeps it.
struct Spot {
    source: Source,
    kind: Option<Kind>,
    readable: bool,
    /// Its value as last read, whose type a write of it takes.
    seen: Option<PropertyValue>,
}

/// What a connection holds.
struct Link {
    client: Arc<Client>,
    /// The device's B/IP address: its IPv4 address and port.
    to: [u8; 6],
    /// Whether the device takes ReadPropertyMultiple.
    rpm: bool,
    cov: Option<Cov>,
}

/// The subscriptions of a device with `cov` on.
struct Cov {
    events: broadcast::Receiver<CovEvent>,
    renewing: JoinHandle<()>,
    failed: mpsc::Receiver<String>,
    /// What the first notifications could not give: refused subscriptions.
    pending: Vec<(usize, Reading)>,
}

/// A BACnet device for the gateway.
pub struct BacnetDriver {
    settings: Settings,
    spots: Vec<Spot>,
    /// The readable points of each poll group.
    groups: Vec<Vec<usize>>,
    /// The points on each object's present value, for notifications.
    by_object: HashMap<ObjectIdentifier, Vec<usize>>,
    process_id: u32,
    link: Option<Link>,
}

impl BacnetDriver {
    /// A driver for `device`'s points, each source an object's property.
    pub fn new(settings: Settings, device: &Device) -> Result<BacnetDriver, String> {
        let spots = device
            .points
            .iter()
            .map(|p| {
                let source =
                    Source::parse(&p.source).map_err(|e| format!("point {:?}: {e}", p.name))?;
                if settings.cov && p.access.readable() && !source.is_present_value() {
                    return Err(format!(
                        "point {:?}: with cov on, a point is an object's present value, which {} is not",
                        p.name, source
                    ));
                }
                Ok(Spot {
                    source,
                    kind: p.kind.or(source.kind()),
                    readable: p.access.readable(),
                    seen: None,
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        let mut groups = vec![Vec::new(); device.groups.len().max(1)];
        let mut by_object: HashMap<ObjectIdentifier, Vec<usize>> = HashMap::new();
        for (i, p) in device.points.iter().enumerate() {
            if spots[i].readable {
                if let Some(group) = groups.get_mut(p.group) {
                    group.push(i);
                }
                if spots[i].source.is_present_value() {
                    by_object.entry(spots[i].source.object).or_default().push(i);
                }
            }
        }
        Ok(BacnetDriver {
            settings,
            spots,
            groups,
            by_object,
            // Tells this gateway's notifications from another's, here and
            // in another program on the same computer.
            process_id: (std::process::id() << 8)
                ^ NEXT_PROCESS.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            link: None,
        })
    }

    fn link(&mut self) -> Result<&mut Link, DriverError> {
        self.link
            .as_mut()
            .ok_or_else(|| DriverError::Link("not connected".into()))
    }

    /// What a failed call means for the driver: a refusal, or a
    /// connection to make again.
    fn failed(&mut self, error: Error) -> DriverError {
        if is_link(&error) {
            self.link = None;
            DriverError::Link(said(&error))
        } else {
            DriverError::Device(said(&error))
        }
    }

    /// The properties to read for `indexes`, by object, with each present
    /// value's Status_Flags when they are wanted.
    fn specs(&self, indexes: &[usize]) -> Vec<ReadAccessSpecification> {
        let mut specs: Vec<ReadAccessSpecification> = Vec::new();
        for &i in indexes {
            let source = &self.spots[i].source;
            let mut wanted = vec![PropertyReference {
                property_identifier: source.property,
                property_array_index: source.index,
            }];
            if self.settings.status_flags
                && source.is_present_value()
                && source::family(source.object.object_type()) != source::Family::Other
            {
                wanted.push(PropertyReference {
                    property_identifier: PropertyIdentifier::STATUS_FLAGS,
                    property_array_index: None,
                });
            }
            let spec = match specs
                .iter_mut()
                .find(|s| s.object_identifier == source.object)
            {
                Some(spec) => spec,
                None => {
                    specs.push(ReadAccessSpecification {
                        object_identifier: source.object,
                        list_of_property_references: Vec::new(),
                    });
                    specs.last_mut().expect("just pushed")
                }
            };
            for w in wanted {
                if !spec.list_of_property_references.contains(&w) {
                    spec.list_of_property_references.push(w);
                }
            }
        }
        specs
    }

    /// Read `specs`, as [`read::read`] does.
    async fn read(&mut self, specs: Vec<ReadAccessSpecification>) -> Result<Answers, DriverError> {
        let link = self.link()?;
        let (client, to, mut rpm) = (Arc::clone(&link.client), link.to, link.rpm);
        let answers = read::read(&client, &to, &mut rpm, specs, &self.settings.addr).await;
        if let Some(link) = self.link.as_mut() {
            link.rpm = rpm;
        }
        answers.map_err(|e| self.failed(e))
    }

    /// Subscribe to every object a point reads the present value of.
    /// Refused subscriptions make their points bad.
    async fn subscribe(&mut self) -> Result<(), DriverError> {
        let objects: Vec<ObjectIdentifier> = self.by_object.keys().copied().collect();
        let (process_id, lifetime) = (self.process_id, self.settings.cov_lifetime);
        let link = self.link()?;
        let (client, to) = (Arc::clone(&link.client), link.to);
        let events = client.cov_notifications();
        let mut pending = Vec::new();
        let mut taken = Vec::new();
        for object in objects {
            match client
                .subscribe_cov(
                    &to,
                    process_id,
                    object,
                    false,
                    Some(lifetime.as_secs() as u32),
                )
                .await
            {
                Ok(()) => taken.push(object),
                Err(e) if is_link(&e) => return Err(self.failed(e)),
                Err(e) => {
                    let why = format!("the device refused a COV subscription: {}", said(&e));
                    for &i in &self.by_object[&object] {
                        pending.push((i, Reading::Bad(why.clone())));
                    }
                }
            }
        }
        let (tell, failed) = mpsc::channel(1);
        let renewing = tokio::spawn(async move {
            loop {
                tokio::time::sleep(lifetime / 2).await;
                for &object in &taken {
                    let renewed = client
                        .subscribe_cov(
                            &to,
                            process_id,
                            object,
                            false,
                            Some(lifetime.as_secs() as u32),
                        )
                        .await;
                    if let Err(e) = renewed {
                        if is_link(&e) {
                            let _ = tell
                                .send(format!("renewing a COV subscription: {}", said(&e)))
                                .await;
                            return;
                        }
                    }
                }
            }
        });
        self.link()?.cov = Some(Cov {
            events,
            renewing,
            failed,
            pending,
        });
        Ok(())
    }

    /// The readings a notification gives.
    fn notified(&mut self, event: CovEvent, out: &mut Vec<(usize, Reading)>) {
        let CovEvent::Object(n) = event else { return };
        let n = n.notification;
        if n.subscriber_process_identifier != self.process_id {
            return;
        }
        let Some(indexes) = self.by_object.get(&n.monitored_object_identifier).cloned() else {
            return;
        };
        let mut present = None;
        let mut flags = None;
        for v in &n.list_of_values {
            match v.property_identifier {
                PropertyIdentifier::PRESENT_VALUE => present = Some(decode(&v.value)),
                PropertyIdentifier::STATUS_FLAGS => flags = decode(&v.value).ok(),
                _ => {}
            }
        }
        let Some(present) = present else { return };
        for i in indexes {
            let spot = &mut self.spots[i];
            let reading = match &present {
                Ok(value) => {
                    spot.seen = Some(value.clone());
                    let reading = value::reading(value, &spot.source, spot.kind);
                    match (&flags, self.settings.status_flags) {
                        (Some(flags), true) => value::judged(reading, flags),
                        _ => reading,
                    }
                }
                Err(why) => Reading::Bad(why.clone()),
            };
            out.push((i, reading));
        }
    }
}

/// Whether `error` means the device is not answering, so the gateway
/// connects again, rather than refusing.
fn is_link(error: &Error) -> bool {
    matches!(
        error,
        Error::Timeout(_)
            | Error::Remote(RemoteError::Abort {
                reason: AbortReason::TSM_TIMEOUT
            })
            | Error::State(..)
            | Error::RequestCutOff { .. }
    )
}

/// Whether `error` says the device does not take ReadPropertyMultiple (or
/// cannot answer one this big), so one property a request is the way.
fn no_rpm(error: &Error) -> bool {
    match error {
        Error::Remote(RemoteError::Reject { reason }) => {
            *reason == RejectReason::UNRECOGNIZED_SERVICE
        }
        Error::Remote(RemoteError::Abort { reason }) => matches!(
            *reason,
            AbortReason::SEGMENTATION_NOT_SUPPORTED | AbortReason::BUFFER_OVERFLOW
        ),
        Error::Remote(RemoteError::Error { code, .. }) => {
            *code == ErrorCode::SERVICE_REQUEST_DENIED
        }
        _ => false,
    }
}

/// What a failure says, in words: the common refusals plainly, the rest
/// as BACnet names them.
fn said(error: &Error) -> String {
    let code = match error {
        Error::Remote(RemoteError::Error { code, .. }) => Some(*code),
        Error::Structured { code, .. } => Some(*code),
        _ => None,
    };
    match code {
        Some(ErrorCode::UNKNOWN_OBJECT) => "no such object on the device".into(),
        Some(ErrorCode::UNKNOWN_PROPERTY) => "the object has no such property".into(),
        Some(ErrorCode::WRITE_ACCESS_DENIED) => "the device does not let it be written".into(),
        Some(ErrorCode::VALUE_OUT_OF_RANGE) => "the device says the value is out of range".into(),
        Some(ErrorCode::INVALID_DATA_TYPE) => "the device wants another type of value".into(),
        Some(ErrorCode::PROPERTY_IS_NOT_AN_ARRAY) => "the property is not an array".into(),
        Some(ErrorCode::INVALID_ARRAY_INDEX) => "no such element in the array".into(),
        Some(ErrorCode::READ_ACCESS_DENIED) => "the device does not let it be read".into(),
        _ => match error {
            Error::Timeout(_)
            | Error::Remote(RemoteError::Abort {
                reason: AbortReason::TSM_TIMEOUT,
            }) => "the device does not answer".into(),
            other => other.to_string(),
        },
    }
}

/// The device's IPv4 address and port, as a B/IP address.
async fn station(addr: &str) -> Result<[u8; 6], String> {
    let found: Vec<SocketAddr> = tokio::net::lookup_host(addr)
        .await
        .map_err(|e| format!("{addr}: {e}"))?
        .collect();
    let v4 = found
        .iter()
        .find_map(|a| match a {
            SocketAddr::V4(v4) => Some(*v4),
            SocketAddr::V6(_) => None,
        })
        .ok_or_else(|| format!("{addr}: BACnet/IP needs an IPv4 address"))?;
    let ip = v4.ip().octets();
    let port = v4.port().to_be_bytes();
    Ok([ip[0], ip[1], ip[2], ip[3], port[0], port[1]])
}

/// Start a client, as `settings` say, and find the device at `addr`.
async fn start(settings: &Settings) -> Result<(Client, [u8; 6]), String> {
    let to = station(&settings.addr).await?;
    let transport = BipTransport::new(settings.interface, settings.local_port, Ipv4Addr::BROADCAST);
    let config = ClientConfig {
        apdu_timeout_ms: settings.timeout.as_millis().min(u64::MAX.into()) as u64,
        apdu_retries: settings.retries,
        ..ClientConfig::default()
    };
    let client = BACnetClient::start(config, transport)
        .await
        .map_err(|e| format!("starting BACnet/IP on port {}: {e}", settings.local_port))?;
    Ok((client, to))
}

/// The device object to ask the device about itself: its own instance
/// when given, else the wildcard every device answers to as itself.
fn device_object(settings: &Settings) -> ObjectIdentifier {
    let instance = settings.device_id.unwrap_or(4_194_303);
    ObjectIdentifier::new(ObjectType::DEVICE, instance)
        .unwrap_or_else(|_| ObjectIdentifier::new(ObjectType::DEVICE, 4_194_303).expect("wildcard"))
}

#[async_trait]
impl Driver for BacnetDriver {
    fn describe(&self) -> String {
        match self.settings.device_id {
            Some(id) => format!("bacnet {} device {id}", self.settings.addr),
            None => format!("bacnet {}", self.settings.addr),
        }
    }

    async fn connect(&mut self) -> Result<(), DriverError> {
        let (mut client, to) = start(&self.settings).await.map_err(DriverError::Link)?;
        // A device that does not answer is down, not a device whose
        // points are all bad.
        let me = device_object(&self.settings);
        match client
            .read_property(&to, me, PropertyIdentifier::OBJECT_NAME, None)
            .await
        {
            Ok(ack) => {
                if let Ok(PropertyValue::CharacterString(name)) = decode(&ack.property_value) {
                    tracing::info!("bacnet {}: device {:?}", self.settings.addr, name);
                }
            }
            Err(e) if is_link(&e) => {
                let _ = client.stop().await;
                return Err(DriverError::Link(said(&e)));
            }
            Err(e) if self.settings.device_id.is_some() => {
                let _ = client.stop().await;
                return Err(DriverError::Link(format!(
                    "device {}: {}: check its device_id",
                    me.instance_number(),
                    said(&e)
                )));
            }
            // A device that does not take the wildcard still answers.
            Err(_) => {}
        }
        self.link = Some(Link {
            client: Arc::new(client),
            to,
            rpm: true,
            cov: None,
        });
        if self.settings.cov {
            self.subscribe().await?;
        }
        Ok(())
    }

    async fn disconnect(&mut self) {
        let Some(link) = self.link.take() else { return };
        if let Some(cov) = link.cov {
            cov.renewing.abort();
            let _ = cov.renewing.await;
            // Tell the device, briefly; it lets them lapse otherwise.
            let objects: Vec<ObjectIdentifier> = self.by_object.keys().copied().collect();
            let _ = tokio::time::timeout(std::time::Duration::from_secs(1), async {
                for object in objects {
                    let _ = link
                        .client
                        .unsubscribe_cov(&link.to, self.process_id, object)
                        .await;
                }
            })
            .await;
        }
        if let Ok(mut client) = Arc::try_unwrap(link.client) {
            let _ = client.stop().await;
        }
    }

    fn pushes(&self) -> bool {
        self.settings.cov
    }

    async fn poll(
        &mut self,
        group: usize,
        out: &mut Vec<(usize, Reading)>,
    ) -> Result<(), DriverError> {
        let indexes = self.groups.get(group).cloned().unwrap_or_default();
        let specs = self.specs(&indexes);
        for chunk in specs.chunks(self.settings.batch) {
            let answers = self.read(chunk.to_vec()).await?;
            for &i in &indexes {
                let source = self.spots[i].source;
                if !chunk.iter().any(|s| s.object_identifier == source.object) {
                    continue;
                }
                let reading = match answers.get(source.object, source.property, source.index) {
                    Some(Ok(value)) => {
                        self.spots[i].seen = Some(value.clone());
                        let reading = value::reading(value, &source, self.spots[i].kind);
                        match answers.get(source.object, PropertyIdentifier::STATUS_FLAGS, None) {
                            Some(Ok(flags)) if source.is_present_value() => {
                                value::judged(reading, flags)
                            }
                            _ => reading,
                        }
                    }
                    Some(Err(why)) => Reading::Bad(why.clone()),
                    None => Reading::Bad("the device did not answer for it".into()),
                };
                out.push((i, reading));
            }
        }
        Ok(())
    }

    async fn changes(&mut self, out: &mut Vec<(usize, Reading)>) -> Result<(), DriverError> {
        let Some(cov) = self.link.as_mut().and_then(|l| l.cov.as_mut()) else {
            return std::future::pending().await;
        };
        if !cov.pending.is_empty() {
            out.append(&mut cov.pending);
            return Ok(());
        }
        tokio::select! {
            event = cov.events.recv() => match event {
                Ok(event) => {
                    self.notified(event, out);
                    Ok(())
                }
                // Fell behind, or the client is gone: subscribe again,
                // which sends every value afresh.
                Err(e) => {
                    self.link = None;
                    Err(DriverError::Link(format!("COV notifications: {e}")))
                }
            },
            why = cov.failed.recv() => {
                self.link = None;
                Err(DriverError::Link(why.unwrap_or_else(|| "COV renewal stopped".into())))
            }
        }
    }

    async fn write(&mut self, index: usize, raw: &Value) -> Result<(), DriverError> {
        let spot = &self.spots[index];
        let source = spot.source;
        let value = value::to_value(raw, &source, spot.kind, spot.seen.as_ref())
            .map_err(DriverError::Device)?;
        let mut bytes = BytesMut::new();
        encode_property_value(&mut bytes, &value)
            .map_err(|e| DriverError::Device(format!("cannot encode it: {e}")))?;
        // A present value is commanded at the gateway's priority; another
        // property is written as it is.
        let priority = source.is_present_value().then_some(self.settings.priority);
        let link = self.link()?;
        let (client, to) = (Arc::clone(&link.client), link.to);
        match client
            .write_property(
                &to,
                source.object,
                source.property,
                source.index,
                bytes.to_vec(),
                priority,
            )
            .await
        {
            Ok(()) => Ok(()),
            Err(e) => Err(self.failed(e)),
        }
    }
}

/// How the BACnet gateway reads points: an object's property each, typed
/// by the object or the device, so a byte order means nothing.
pub struct BacnetSources;

impl Sources for BacnetSources {
    fn resolve(
        &self,
        point: &PointConfig,
        kind: Option<Kind>,
        _access: Access,
    ) -> Result<Option<Kind>, String> {
        let source = Source::parse(&point.source)?;
        if point.order.is_some() {
            return Err("a BACnet value is typed by the device, so it takes no order".into());
        }
        match (source.kind(), kind) {
            (_, Some(kind @ (Kind::Bcd16 | Kind::Bcd32))) => {
                Err(format!("{} is for register devices", kind.name()))
            }
            (Some(Kind::Bool), Some(kind)) if kind != Kind::Bool => Err(format!(
                "{source} is a binary object: a bool, not a {}",
                kind.name()
            )),
            (from_object, kind) => Ok(kind.or(from_object)),
        }
    }
}

#[cfg(test)]
mod tests;
