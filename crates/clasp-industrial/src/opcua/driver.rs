//! The OPC UA driver: a session per connect, a subscription per poll
//! group, and the session's events watched so a lost server is noticed.
//!
//! The library's own reconnecting is off: the gateway reconnects, with
//! its waits and status, and a fresh session makes the subscriptions again.

use async_trait::async_trait;
use clasp_core::Value;
use futures::StreamExt;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use ua::client::transport::TcpConnector;
use ua::client::{
    Client, ClientBuilder, DataChangeCallback, IdentityToken, Password, Session, SessionEventLoop,
    SessionPollResult,
};
use ua::crypto::{CertificateStore, CertificateStoreConfig};
use ua::types::{
    AttributeId, DataValue, Error, MonitoredItemCreateRequest, NodeId, ReadValueId,
    TimestampsToReturn, UserTokenType, Variant, WriteValue,
};

use super::source::{parse, Source};
use super::trust::{self, Complaint, Trust};
use super::value::{name, reading, to_variant, type_of};
use super::{endpoint, Settings};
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
    /// The node's data type, read at connect for a writable point.
    data_type: Option<NodeId>,
    /// The built-in type of the last value seen.
    seen: Option<u32>,
}

enum Event {
    Change(usize, Reading, Option<u32>),
    Lost(String),
}

struct Live {
    session: Arc<Session>,
    watcher: JoinHandle<()>,
}

impl Drop for Live {
    fn drop(&mut self) {
        self.watcher.abort();
    }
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

/// Statuses that mean the connection, not the request, failed.
const LINK_STATUSES: &[&str] = &[
    "BadTimeout",
    "BadRequestTimeout",
    "BadCommunicationError",
    "BadConnectionClosed",
    "BadConnectionRejected",
    "BadNotConnected",
    "BadDisconnect",
    "BadServerHalted",
    "BadServerNotConnected",
    "BadSecureChannelClosed",
    "BadSecureChannelIdInvalid",
    "BadSessionClosed",
    "BadSessionIdInvalid",
    "BadSessionNotActivated",
    "BadShutdown",
    "BadTcpInternalError",
    "BadNoCommunication",
];

fn words(error: &Error) -> String {
    let status = name(error.status());
    let text = error.to_string();
    match text.split_once("): ") {
        Some((_, context)) if !context.is_empty() => format!("{status}: {context}"),
        _ => status,
    }
}

fn classify(error: Error) -> DriverError {
    if LINK_STATUSES.contains(&name(error.status()).as_str()) {
        DriverError::Link(words(&error))
    } else {
        DriverError::Device(words(&error))
    }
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

    /// Why the session did not come up, in words that say what to do.
    fn explain(&self, status: String) -> String {
        if let Some(why) = self
            .complaint
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            return why;
        }
        let pki = self.settings.pki_dir.display();
        match status.as_str() {
            "BadCertificateUntrusted" | "BadSecurityChecksFailed"
                if self.settings.trust == Trust::Listed =>
            {
                format!(
                    "the server's certificate is not trusted yet: check it, then move it \
                     from {pki}/rejected/certs to {pki}/trusted/certs ({status})"
                )
            }
            "BadIdentityTokenRejected" | "BadIdentityTokenInvalid" | "BadUserAccessDenied" => {
                format!("the server refused the user name or password ({status})")
            }
            _ => status,
        }
    }

    async fn open(&mut self) -> Result<(), DriverError> {
        let settings = self.settings.clone();
        if self.client.is_none() {
            let client = build_client(&settings, &self.complaint).map_err(DriverError::Link)?;
            self.client = Some(client);
        }
        let client = self.client.as_mut().expect("the client was just built");
        *self.complaint.lock().unwrap_or_else(|e| e.into_inner()) = None;
        let endpoints = client
            .get_server_endpoints_from_url(settings.url.as_str())
            .await
            .map_err(|e| DriverError::Link(format!("{}: {}", settings.url, words(&e))))?;
        let token = if settings.user.is_some() {
            UserTokenType::UserName
        } else {
            UserTokenType::Anonymous
        };
        let endpoint = endpoint::pick(
            &endpoints,
            &settings.url,
            settings.policy,
            settings.mode,
            token,
        )
        .map_err(DriverError::Link)?;
        let identity = match &settings.user {
            Some((user, password)) => {
                IdentityToken::UserName(user.clone(), Password::new(password.clone()))
            }
            None => IdentityToken::Anonymous,
        };
        let (session, event_loop) = client
            .connect_to_endpoint_directly(endpoint, identity)
            .map_err(|e| DriverError::Link(words(&e)))?;
        let (sender, events) = mpsc::unbounded_channel();
        self.events = events;
        let (up, is_up) = oneshot::channel();
        self.live = Some(Live {
            session: Arc::clone(&session),
            watcher: tokio::spawn(watch(event_loop, up, sender.clone())),
        });
        match is_up.await {
            Ok(Ok(())) => {}
            Ok(Err(status)) => return Err(DriverError::Link(self.explain(status))),
            Err(_) => return Err(DriverError::Link("the session ended".into())),
        }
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
            let items: Vec<MonitoredItemCreateRequest> = members
                .iter()
                .map(|(index, node)| {
                    let mut request: MonitoredItemCreateRequest = node.clone().into();
                    let p = &mut request.requested_parameters;
                    p.client_handle = *index as u32 + 1;
                    p.sampling_interval = f64::from(ms);
                    p.queue_size = 1;
                    p.discard_oldest = true;
                    request
                })
                .collect();
            let created = session
                .create_monitored_items(subscription, TimestampsToReturn::Both, items)
                .await
                .map_err(classify)?;
            for ((index, _), item) in members.iter().zip(created) {
                let status = item.result.status_code;
                if !status.is_good() {
                    let _ = sender.send(Event::Change(*index, Reading::Bad(name(status)), None));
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

/// Drive the session's event loop, saying when it is up, and when it is
/// lost after that.
async fn watch(
    event_loop: SessionEventLoop<TcpConnector>,
    up: oneshot::Sender<Result<(), String>>,
    events: mpsc::UnboundedSender<Event>,
) {
    let mut stream = Box::pin(event_loop.enter());
    let mut up = Some(up);
    let why = loop {
        match stream.next().await {
            Some(Ok(SessionPollResult::Reconnected(_))) => {
                if let Some(up) = up.take() {
                    let _ = up.send(Ok(()));
                }
            }
            Some(Ok(
                SessionPollResult::ConnectionLost(status)
                | SessionPollResult::ReconnectFailed(status),
            )) => break name(status),
            Some(Ok(_)) => {}
            Some(Err(status)) => break name(status),
            None => break "the session ended".to_string(),
        }
    };
    match up.take() {
        Some(up) => {
            let _ = up.send(Err(why));
        }
        None => {
            let _ = events.send(Event::Lost(why));
        }
    }
}

fn build_client(settings: &Settings, complaint: &Complaint) -> Result<Client, String> {
    let builder = ClientBuilder::new()
        .application_name("CLASP industrial gateway")
        .application_uri("urn:clasp:industrial")
        .product_uri("urn:clasp:industrial")
        .pki_dir(&settings.pki_dir)
        .create_sample_keypair(true)
        .session_retry_limit(0)
        .recreate_subscriptions(false)
        .request_timeout(settings.timeout)
        .keep_alive_interval(Duration::from_secs(5))
        .max_failed_keep_alive_count(3);
    if !settings.needs_identity() {
        // Nothing to sign, encrypt or send a password for: no certificate
        // of our own, and nothing written to the PKI directory.
        let store = CertificateStore::new_in_memory(CertificateStoreConfig::default());
        return Ok(Client::new_with_certificate_store(
            builder.into_config(),
            store,
        ));
    }
    let builder = match settings.trust {
        Trust::Any => builder.trust_server_certs(true).verify_server_certs(false),
        Trust::Listed => builder.trust_server_certs(false).verify_server_certs(true),
        Trust::First => builder.certificate_validator(trust::pinning(
            trust::pinned_file(&settings.pki_dir, &settings.url),
            Arc::clone(complaint),
        )),
    };
    builder
        .client()
        .map_err(|errors| format!("the OPC UA client: {}", errors.join("; ")))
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
            let _ = tokio::time::timeout(Duration::from_secs(2), live.session.disconnect()).await;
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
