//! KNX building automation over KNXnet/IP, on the `knust` crate.
//!
//! A point is a group address with its datapoint type, as ETS shows them
//! (`1/2/3 9.001`). The gateway listens to the bus through an IP
//! interface (a tunnel, over UDP or TCP) or an IP router (routing), so
//! every write and answer to a group address is a change; once connected
//! it asks for each readable point's value, a few each second. A write
//! sends a group write and, since the bus does not echo it, publishes the
//! value written for every point on that group address.

mod settings;
mod source;
mod value;

use async_trait::async_trait;
use knust::client::callbacks::{
    ConnectionCallbackFn, ConnectionState, OutgoingTelegrams, TelegramCallbackFn, TelegramFilter,
};
use knust::protocol::address::{Address, RawGroupAddress};
use knust::protocol::dpt::DptType;
use knust::protocol::telegram::{Telegram, TelegramType};
use knust::{AutoReconnect, Knx};
use std::collections::{HashMap, VecDeque};
use tokio::sync::mpsc;
use tokio::time::Instant;

use crate::config::Device;
use crate::datatype::Kind;
use crate::driver::{Driver, DriverError, Reading, Sources};
use crate::point::{Access, PointConfig};
pub use settings::{Connection, Settings, OPTIONS};
pub use source::{dpt, group_address, Source};

/// What the bus said, as the client's callbacks pass it on.
enum Heard {
    Telegram(Telegram),
    Lost(String),
}

/// A gateway's link to the bus.
pub struct KnxDriver {
    settings: Settings,
    /// Each point's group address and datapoint type, by index.
    points: Vec<(RawGroupAddress, DptType)>,
    by_address: HashMap<RawGroupAddress, Vec<usize>>,
    /// The group addresses asked for once connected.
    readable: Vec<RawGroupAddress>,
    knx: Option<Knx>,
    heard: Option<mpsc::UnboundedReceiver<Heard>>,
    to_read: VecDeque<RawGroupAddress>,
    next_read: Instant,
    /// What this gateway wrote, given out as changes: the bus does not
    /// send a client its own telegrams.
    wrote: Vec<(usize, Reading)>,
}

impl KnxDriver {
    pub fn new(settings: Settings, device: &Device) -> Result<KnxDriver, String> {
        let mut points = Vec::new();
        let mut by_address: HashMap<RawGroupAddress, Vec<usize>> = HashMap::new();
        let mut readable = Vec::new();
        for (index, point) in device.points.iter().enumerate() {
            let source = Source::parse(&point.source)?;
            let dpt = source_dpt(&source, point.kind)?;
            points.push((source.address, dpt));
            by_address.entry(source.address).or_default().push(index);
            if point.access.readable() && !readable.contains(&source.address) {
                readable.push(source.address);
            }
        }
        Ok(KnxDriver {
            settings,
            points,
            by_address,
            readable,
            knx: None,
            heard: None,
            to_read: VecDeque::new(),
            next_read: Instant::now(),
            wrote: Vec::new(),
        })
    }

    /// The readings a telegram carries, for every point on its address.
    fn readings(&self, telegram: &Telegram, out: &mut Vec<(usize, Reading)>) {
        if !matches!(
            telegram.telegram_type,
            TelegramType::GroupValueWrite | TelegramType::GroupValueResponse
        ) {
            return;
        }
        let Address::Group(address) = telegram.destination else {
            return;
        };
        for &index in self.by_address.get(&address).into_iter().flatten() {
            let dpt = self.points[index].1;
            let reading = match value::decode(dpt, &telegram.payload) {
                Ok(v) => Reading::Good(v),
                Err(why) => Reading::Bad(format!(
                    "{address} sent {:02X?}, not a {}: {why}",
                    telegram.payload,
                    dpt.number_str()
                )),
            };
            out.push((index, reading));
        }
    }

    fn knx(&self) -> Result<&Knx, DriverError> {
        match &self.knx {
            Some(knx) if knx.is_connected() => Ok(knx),
            _ => Err(DriverError::Link("not connected to the bus".into())),
        }
    }
}

/// The datapoint type of a point: its source's, else 1.001 for a bool.
fn source_dpt(source: &Source, kind: Option<Kind>) -> Result<DptType, String> {
    match (source.dpt, kind) {
        (Some(dpt), _) => Ok(dpt),
        (None, Some(Kind::Bool)) => Ok(DptType::Switch),
        (None, _) => Err(format!(
            "{source}: give its datapoint type after the address, such as {} 9.001",
            source.address
        )),
    }
}

/// Passes what the client hears to the driver.
struct Listener {
    to: mpsc::UnboundedSender<Heard>,
}

/// Why a write did not go out: a telegram the interface refused or could
/// not take is that write's failure; only a connection gone is the link's,
/// so one refused write does not cut off every point.
fn sent_failed(address: impl std::fmt::Display, e: &knust::KnxError) -> DriverError {
    use knust::error::TransportError as T;
    use knust::KnxError as K;
    let why = format!("{address}: {e}");
    match e {
        K::Transport(T::NegativeConfirmation | T::QueueFull)
        | K::Device(_)
        | K::Protocol(_)
        | K::Address(_) => DriverError::Device(why),
        _ => DriverError::Link(why),
    }
}

#[async_trait]
impl TelegramCallbackFn for Listener {
    async fn call(&self, telegram: &Telegram) {
        let _ = self.to.send(Heard::Telegram(telegram.clone()));
    }
}

#[async_trait]
impl ConnectionCallbackFn for Listener {
    async fn call(&self, state: ConnectionState) {
        if matches!(
            state,
            ConnectionState::Disconnected | ConnectionState::Error
        ) {
            let _ = self
                .to
                .send(Heard::Lost(format!("the KNX connection is {state}")));
        }
    }
}

#[async_trait]
impl Driver for KnxDriver {
    fn describe(&self) -> String {
        self.settings.describe()
    }

    async fn connect(&mut self) -> Result<(), DriverError> {
        let s = &self.settings;
        let link = |e: knust::KnxError| DriverError::Link(e.to_string());
        let mut builder = Knx::builder()
            .individual_address(
                s.individual_address
                    .parse()
                    .map_err(|e: knust::KnxError| DriverError::Link(e.to_string()))?,
            )
            .timeout(s.timeout)
            .auto_reconnect(AutoReconnect::Disabled);
        if let Some(ip) = s.local_ip {
            builder = builder.local_ip(ip);
        }
        builder = match (s.connection, &s.gateway) {
            (Connection::Routing, _) => builder.routing(s.interface),
            (connection, Some(gateway)) => {
                let at = tokio::net::lookup_host(gateway.as_str())
                    .await
                    .map_err(|e| DriverError::Link(format!("{gateway}: {e}")))?
                    .next()
                    .ok_or_else(|| DriverError::Link(format!("{gateway} has no address")))?;
                if connection == Connection::Tcp {
                    builder.tcp_tunnel(at)
                } else {
                    builder.tunnel(at)
                }
            }
            (_, None) => return Err(DriverError::Link("no KNX IP interface given".into())),
        };
        let (to, heard) = mpsc::unbounded_channel();
        let addresses: Vec<RawGroupAddress> = self.by_address.keys().copied().collect();
        builder = builder
            .telegram_callback_filtered(
                Listener { to: to.clone() },
                TelegramFilter::GroupAddresses(addresses),
                OutgoingTelegrams::Exclude,
            )
            .map_err(link)?
            .connection_callback(Listener { to })
            .map_err(link)?;
        let knx = tokio::time::timeout(s.timeout * 2, builder.connect())
            .await
            .map_err(|_| DriverError::Link("the KNX IP interface did not answer".into()))?
            .map_err(link)?;
        self.knx = Some(knx);
        self.heard = Some(heard);
        self.to_read = if self.settings.read_on_start {
            self.readable.iter().copied().collect()
        } else {
            VecDeque::new()
        };
        self.next_read = Instant::now();
        Ok(())
    }

    async fn disconnect(&mut self) {
        self.heard = None;
        if let Some(knx) = self.knx.take() {
            let _ = tokio::time::timeout(self.settings.timeout, knx.shutdown()).await;
        }
    }

    fn pushes(&self) -> bool {
        true
    }

    async fn poll(
        &mut self,
        _group: usize,
        _out: &mut Vec<(usize, Reading)>,
    ) -> Result<(), DriverError> {
        Ok(())
    }

    async fn changes(&mut self, out: &mut Vec<(usize, Reading)>) -> Result<(), DriverError> {
        if !self.wrote.is_empty() {
            out.append(&mut self.wrote);
            return Ok(());
        }
        loop {
            let reading = !self.to_read.is_empty();
            let Some(heard) = self.heard.as_mut() else {
                return Err(DriverError::Link("not connected to the bus".into()));
            };
            tokio::select! {
                got = heard.recv() => {
                    let mut got = got;
                    loop {
                        match got {
                            Some(Heard::Telegram(t)) => self.readings(&t, out),
                            Some(Heard::Lost(why)) => return Err(DriverError::Link(why)),
                            None => return Err(DriverError::Link("the KNX client stopped".into())),
                        }
                        // Take what else is waiting, in one go.
                        got = match self.heard.as_mut().map(|h| h.try_recv()) {
                            Some(Ok(next)) => Some(next),
                            _ => break,
                        };
                    }
                    if !out.is_empty() {
                        return Ok(());
                    }
                }
                _ = tokio::time::sleep_until(self.next_read), if reading => {
                    let address = self.to_read[0];
                    self.knx()?
                        .send_telegram(&Telegram::group_read(address))
                        .await
                        .map_err(|e| DriverError::Link(e.to_string()))?;
                    // Taken off only once sent: dropped before, it is
                    // asked for again.
                    self.to_read.pop_front();
                    self.next_read = Instant::now() + self.settings.read_gap;
                }
            }
        }
    }

    async fn write(&mut self, index: usize, raw: &clasp_core::Value) -> Result<(), DriverError> {
        let (address, dpt) = self.points[index];
        let payload = value::encode(dpt, raw).map_err(DriverError::Device)?;
        // What the bus now holds, as every point on the address reads it.
        let held = value::decode(dpt, &payload).map_err(DriverError::Device)?;
        let mut telegram = Telegram::group_write(address, payload);
        telegram.compact_payload = value::compact(dpt);
        self.knx()?
            .send_telegram_confirmed(&telegram)
            .await
            .map_err(|e| sent_failed(address, &e))?;
        let mut wrote = Vec::new();
        let echo = Telegram {
            telegram_type: TelegramType::GroupValueWrite,
            ..telegram
        };
        self.readings(&echo, &mut wrote);
        for (i, reading) in &mut wrote {
            if *i == index {
                *reading = Reading::Good(held.clone());
            }
        }
        self.wrote.extend(wrote);
        Ok(())
    }
}

/// How the KNX gateway reads points: a group address and the datapoint
/// type its bytes are.
pub struct KnxSources;

impl Sources for KnxSources {
    fn resolve(
        &self,
        point: &PointConfig,
        kind: Option<Kind>,
        _access: Access,
    ) -> Result<Option<Kind>, String> {
        let source = Source::parse(&point.source)?;
        if point.order.is_some() {
            return Err(
                "a KNX value's layout comes from its datapoint type: it takes no order".into(),
            );
        }
        let dpt = source_dpt(&source, kind)?;
        let own = value::kind(dpt);
        match (kind, own) {
            (Some(Kind::Bool), Some(k)) if k != Kind::Bool => Err(format!(
                "{} is not a bool: its datapoint type is {}",
                source.address,
                dpt.number_str()
            )),
            (Some(given), _) => Ok(Some(given)),
            (None, own) => Ok(own),
        }
    }
}

/// The unit a point's datapoint type has, for points that give none.
pub fn unit_of(source: &str) -> Option<String> {
    Source::parse(source).ok()?.dpt.and_then(value::unit)
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
