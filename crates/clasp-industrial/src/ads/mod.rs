//! Beckhoff TwinCAT PLCs over ADS, on the `ads` crate.
//!
//! `ads` talks to the PLC's AMS router at `host` or `host:port` (48898
//! unless given). A point's source is a symbol's name as TwinCAT writes
//! it, `MAIN.fTemp`, `GVL.aSpeeds[3]` or `MAIN.stMotor.fAmps`, typed by
//! the PLC, so a point's `type` is optional; or an index group and offset,
//! `0x4020:10`, with a type. Arrays of numbers read as lists.
//!
//! The PLC must have a route for this computer: its AMS NetId (this
//! computer's address with `.1.1` unless `ams_net_id` says otherwise) at
//! its address. TwinCAT takes one ADS connection from a computer, so every
//! gateway here to one PLC shares one connection.
//!
//! Each poll group is one sum read, with the PLC's symbol version first:
//! after a download or an online change the symbols are looked up again.
//! A write to a symbol goes by a handle the PLC gives for its name, so it
//! lands where the symbol is now, never where it was.
//!
//! With `notify`, the PLC sends each readable point when it changes,
//! looking every poll group interval, as a device notification; a poll
//! then reads only the symbol version, and the points the PLC took no
//! notification for. A new connection, or a new program, adds them again.
//!
//! Options, beside the common ones: `ams_net_id`, `target_net_id` (the
//! PLC's, asked of it over UDP when not given), `ams_port` (851; 801 for
//! TwinCAT 2), `notify` (false) and `timeout_ms` (3000).

mod browse;
mod link;
mod notify;
mod settings;
mod source;
mod symbols;
mod value;
mod write;

use async_trait::async_trait;
use clasp_core::Value;
use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::time::Duration;
use tokio::sync::mpsc;

use crate::config::Device;
use crate::datatype::Kind;
use crate::driver::{Driver, DriverError, Reading, Sources};
use crate::point::{Access, PointConfig};
pub use browse::browse;
use link::Link;
pub use settings::{Settings, OPTIONS, PLC_PORT, TCP_PORT};
pub use source::Source;
use symbols::{Info, Refused};
use value::Shape;
use write::Written;

/// Where a point's bytes are, and what they are.
#[derive(Clone, Debug, PartialEq)]
struct Place {
    group: u32,
    offset: u32,
    shape: Shape,
}

/// A point as the driver keeps it.
struct Spot {
    source: Source,
    kind: Option<Kind>,
    readable: bool,
    /// Its poll group.
    group: usize,
    /// Where it is, or why it is not anywhere.
    place: Result<Place, String>,
}

/// The notifications a gateway added, with `notify` on.
struct Notifying {
    samples: mpsc::UnboundedReceiver<notify::Heard>,
    to: notify::Subscriber,
    /// Each handle's point.
    points: HashMap<u32, usize>,
    /// The points with a handle.
    notified: HashSet<usize>,
    /// Points with a handle and no sample yet: read until one comes.
    unheard: HashSet<usize>,
    /// The client they were added on.
    generation: u64,
    /// Added since the points were last looked up.
    current: bool,
}

impl Notifying {
    fn new() -> Notifying {
        let (to, samples) = mpsc::unbounded_channel();
        Notifying {
            samples,
            to,
            points: HashMap::new(),
            notified: HashSet::new(),
            unheard: HashSet::new(),
            generation: 0,
            current: false,
        }
    }

    /// Whether point `i` comes by notification, so a poll leaves it out.
    fn sent(&self, i: usize) -> bool {
        self.notified.contains(&i) && !self.unheard.contains(&i)
    }

    /// Every handle, the points with them forgotten.
    fn drain(&mut self) -> Vec<u32> {
        self.notified.clear();
        self.unheard.clear();
        self.points.drain().map(|(h, _)| h).collect()
    }
}

/// A TwinCAT PLC for the gateway.
pub struct AdsDriver {
    settings: Settings,
    spots: Vec<Spot>,
    /// The readable points of each poll group.
    groups: Vec<Vec<usize>>,
    link: Option<Link>,
    /// The PLC's symbol version when the points were looked up.
    version: Option<u8>,
    /// Look the points up again before the next read.
    stale: bool,
    /// The PLC takes sum reads.
    sum: bool,
    /// Each poll group's interval, for how often the PLC looks.
    intervals: Vec<Duration>,
    notifying: Option<Notifying>,
}

impl AdsDriver {
    /// A driver for `device`'s points.
    pub fn new(settings: Settings, device: &Device) -> Result<AdsDriver, String> {
        let spots = device
            .points
            .iter()
            .map(|p| {
                let source =
                    Source::parse(&p.source).map_err(|e| format!("point {:?}: {e}", p.name))?;
                let place = match (&source, p.kind) {
                    (Source::Raw { group, offset }, Some(kind)) => Ok(Place {
                        group: *group,
                        offset: *offset,
                        shape: match kind {
                            Kind::String(n) => Shape::Text(usize::from(n)),
                            kind => Shape::One(kind),
                        },
                    }),
                    _ => Err("not looked up yet".to_string()),
                };
                Ok(Spot {
                    source,
                    kind: p.kind,
                    readable: p.access.readable(),
                    group: p.group,
                    place,
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        let mut groups = vec![Vec::new(); device.groups.len().max(1)];
        for (i, p) in device.points.iter().enumerate() {
            if spots[i].readable {
                if let Some(group) = groups.get_mut(p.group) {
                    group.push(i);
                }
            }
        }
        Ok(AdsDriver {
            spots,
            groups,
            link: None,
            version: None,
            stale: true,
            sum: true,
            intervals: device.groups.iter().map(|g| g.interval).collect(),
            notifying: settings.notify.then(Notifying::new),
            settings,
        })
    }

    fn link(&self) -> Result<&Link, DriverError> {
        self.link
            .as_ref()
            .ok_or_else(|| DriverError::Link("not connected".into()))
    }

    /// Run `f` with the PLC's runtime.
    async fn call<T, F>(&self, f: F) -> Result<T, DriverError>
    where
        T: Send + 'static,
        F: for<'c> FnOnce(ads::Device<'c>) -> ads::Result<T> + Send + 'static,
    {
        self.link()?
            .call(self.settings.target, self.settings.port, f)
            .await
    }

    /// Ask the PLC where each symbol is, and the symbol version.
    async fn look_up(&mut self) -> Result<(), DriverError> {
        let wanted: Vec<(usize, String)> = self
            .spots
            .iter()
            .enumerate()
            .filter_map(|(i, s)| match &s.source {
                Source::Symbol(name) => Some((i, name.clone())),
                Source::Raw { .. } => None,
            })
            .collect();
        let names: Vec<String> = wanted.iter().map(|(_, n)| n.clone()).collect();
        let mut sum = self.sum;
        let (found, version, sum) = self
            .call(move |device| {
                let version = symbols::read_many(device, &[symbols::VERSION], &mut sum)?;
                let found = symbols::look_up(device, &names)?;
                Ok((found, version, sum))
            })
            .await?;
        self.sum = sum;
        self.version = version
            .into_iter()
            .next()
            .and_then(Result::ok)
            .and_then(|b| b.first().copied());
        for ((i, _), info) in wanted.into_iter().zip(found) {
            let kind = self.spots[i].kind;
            self.spots[i].place = match info {
                Ok(info) => placed(&info, kind),
                Err(refused) => Err(refused.why),
            };
        }
        self.stale = false;
        if let Some(n) = self.notifying.as_mut() {
            n.current = false;
        }
        Ok(())
    }

    /// With `notify`: add a notification for each readable point placed,
    /// giving back those of before, unless the ones there are current.
    async fn subscribe(&mut self) -> Result<(), DriverError> {
        let Some(n) = self.notifying.as_mut() else {
            return Ok(());
        };
        let link = self
            .link
            .clone()
            .ok_or_else(|| DriverError::Link("not connected".into()))?;
        if n.current && n.generation == link.generation() {
            return Ok(());
        }
        let old = n.drain();
        let (target, port) = (self.settings.target, self.settings.port);
        if !old.is_empty() {
            link.unsubscribe(target, port, old, n.generation).await;
        }
        // What came before is of handles deleted, whose numbers the PLC
        // may give the new ones.
        while n.samples.try_recv().is_ok() {}
        let mut wanted = Vec::new();
        let mut which = Vec::new();
        for (i, spot) in self.spots.iter().enumerate() {
            if let (true, Ok(place)) = (spot.readable, &spot.place) {
                which.push(i);
                wanted.push(notify::Wanted {
                    name: match &spot.source {
                        Source::Symbol(name) => Some(name.clone()),
                        Source::Raw { .. } => None,
                    },
                    group: place.group,
                    offset: place.offset,
                    length: place.shape.size(),
                    cycle: self
                        .intervals
                        .get(spot.group)
                        .copied()
                        .unwrap_or(Duration::from_secs(1)),
                });
            }
        }
        let n = self.notifying.as_mut().expect("notifying");
        let (added, generation) = if wanted.is_empty() {
            (Ok(Vec::new()), link.generation())
        } else {
            link.subscribe(target, port, wanted, n.to.clone()).await?
        };
        n.generation = generation;
        n.current = true;
        let added = match added {
            Ok(added) => added,
            Err(why) => {
                tracing::warn!("ads {}: {why}: its points are read", self.settings.addr);
                return Ok(());
            }
        };
        let mut refused = 0;
        for (i, result) in which.into_iter().zip(added) {
            match result {
                Ok(handle) => {
                    n.points.insert(handle, i);
                    n.notified.insert(i);
                    n.unheard.insert(i);
                }
                Err(why) => {
                    refused += 1;
                    tracing::debug!("ads {}: point {i}: {why}", self.settings.addr);
                }
            }
        }
        tracing::info!(
            "ads {}: {} points by notification{}",
            self.settings.addr,
            n.points.len(),
            if refused > 0 {
                format!(", {refused} read as the PLC took no notification for them")
            } else {
                String::new()
            }
        );
        Ok(())
    }
}

/// Where a symbol the PLC described is, for a point of `kind`.
fn placed(info: &Info, kind: Option<Kind>) -> Result<Place, String> {
    if info.type_name.is_empty() && kind.is_none() {
        return Err("this PLC does not say its symbols' types: give the point a type".into());
    }
    let shape = match (info.type_name.is_empty(), kind) {
        (true, Some(Kind::String(_))) => Shape::Text(info.size),
        (true, Some(kind)) => Shape::One(kind),
        _ => value::shape(info.base_type, &info.type_name, info.size, kind)?,
    };
    if shape.size() > info.size {
        return Err(format!(
            "the PLC says it is {} bytes, fewer than its type takes",
            info.size
        ));
    }
    Ok(Place {
        group: info.group,
        offset: info.offset,
        shape,
    })
}

fn refused(r: Refused) -> Reading {
    Reading::Bad(r.why)
}

#[async_trait]
impl Driver for AdsDriver {
    fn describe(&self) -> String {
        match self.settings.target {
            Some(target) => format!(
                "ads {} ({target}) port {}",
                self.settings.addr, self.settings.port
            ),
            None => format!("ads {} port {}", self.settings.addr, self.settings.port),
        }
    }

    async fn connect(&mut self) -> Result<(), DriverError> {
        let addr = resolve(&self.settings.addr).await?;
        self.link = Some(
            Link::open(addr, self.settings.source, self.settings.timeout)
                .map_err(DriverError::Link)?,
        );
        let (info, (state, _)) = self
            .call(|device| Ok((device.get_info()?, device.get_state()?)))
            .await?;
        tracing::info!(
            "ads {}: {} {}.{}.{}, state {state:?}",
            self.settings.addr,
            info.name,
            info.major,
            info.minor,
            info.version
        );
        self.look_up().await?;
        self.subscribe().await
    }

    async fn disconnect(&mut self) {
        // The connection stays while another gateway here uses it: its
        // notifications go.
        if let (Some(n), Some(link)) = (self.notifying.as_mut(), self.link.as_ref()) {
            let handles = n.drain();
            n.current = false;
            if !handles.is_empty() {
                link.unsubscribe(
                    self.settings.target,
                    self.settings.port,
                    handles,
                    n.generation,
                )
                .await;
            }
        }
        self.link = None;
        self.stale = true;
    }

    async fn poll(
        &mut self,
        group: usize,
        out: &mut Vec<(usize, Reading)>,
    ) -> Result<(), DriverError> {
        let indexes = self.groups.get(group).cloned().unwrap_or_default();
        if indexes.is_empty() {
            return Ok(());
        }
        for _ in 0..2 {
            if self.stale {
                self.look_up().await?;
            }
            // A new program, or a new connection under another gateway.
            self.subscribe().await?;
            let mut places = vec![symbols::VERSION];
            let mut read = Vec::new();
            for &i in &indexes {
                if self.notifying.as_ref().is_some_and(|n| n.sent(i)) {
                    continue;
                }
                if let Ok(place) = &self.spots[i].place {
                    places.push((place.group, place.offset, place.shape.size()));
                    read.push(i);
                }
            }
            let mut sum = self.sum;
            let (results, sum) = self
                .call(move |device| {
                    let results = symbols::read_many(device, &places, &mut sum)?;
                    Ok((results, sum))
                })
                .await?;
            self.sum = sum;
            let mut results = results.into_iter();
            let version = results
                .next()
                .and_then(Result::ok)
                .and_then(|b| b.first().copied());
            if version.is_some() && version != self.version {
                // A download or an online change: the symbols may have moved.
                tracing::info!(
                    "ads {}: the PLC's program changed, looking its symbols up again",
                    self.settings.addr
                );
                self.stale = true;
                continue;
            }
            for &i in &indexes {
                if let Err(why) = &self.spots[i].place {
                    out.push((i, Reading::Bad(why.clone())));
                }
            }
            if let Some(n) = self.notifying.as_mut() {
                for i in &read {
                    n.unheard.remove(i);
                }
            }
            for (i, result) in read.into_iter().zip(results) {
                let reading = match result {
                    Ok(bytes) => match &self.spots[i].place {
                        Ok(place) => value::reading(place.shape, &bytes),
                        Err(why) => Reading::Bad(why.clone()),
                    },
                    Err(r) => {
                        if matches!(r.code, 0x710 | 0x711) {
                            self.stale = true;
                        }
                        refused(r)
                    }
                };
                out.push((i, reading));
            }
            return Ok(());
        }
        Err(DriverError::Link(
            "the PLC's program changed twice while being read".into(),
        ))
    }

    async fn changes(&mut self, out: &mut Vec<(usize, Reading)>) -> Result<(), DriverError> {
        let Some(n) = self.notifying.as_mut() else {
            return std::future::pending().await;
        };
        // Never closed: the gateway holds a sender.
        let Some(first) = n.samples.recv().await else {
            return std::future::pending().await;
        };
        let mut heard = vec![first];
        while let Ok(more) = n.samples.try_recv() {
            heard.push(more);
        }
        let mut closed = false;
        for heard in heard {
            let sample = match heard {
                notify::Heard::Sample(sample) => sample,
                // The connection these were added on, not an older one.
                notify::Heard::Closed(generation) => {
                    closed |= generation == n.generation;
                    continue;
                }
            };
            let Some(&i) = n.points.get(&sample.handle) else {
                continue;
            };
            if let Ok(place) = &self.spots[i].place {
                // Bytes of another size are not this point's.
                if sample.data.len() == place.shape.size() {
                    n.unheard.remove(&i);
                    out.push((i, value::reading(place.shape, &sample.data)));
                }
            }
        }
        if closed {
            n.current = false;
            return Err(DriverError::Link("the connection to the PLC closed".into()));
        }
        Ok(())
    }

    async fn write(&mut self, index: usize, raw: &Value) -> Result<(), DriverError> {
        for _ in 0..2 {
            if self.stale || self.spots[index].place.is_err() {
                self.look_up().await?;
            }
            let place = self.spots[index]
                .place
                .clone()
                .map_err(DriverError::Device)?;
            let bytes = value::encode(place.shape, raw).map_err(DriverError::Device)?;
            let name = match &self.spots[index].source {
                Source::Symbol(name) => Some(name.clone()),
                Source::Raw { .. } => None,
            };
            let known = self.version;
            let at = (place.group, place.offset);
            let written = self
                .call(move |device| write::write(device, name.as_deref(), known, at, &bytes))
                .await?;
            match written {
                Written::Done => return Ok(()),
                Written::Moved => self.stale = true,
                Written::Refused(code) => {
                    if code == 0x710 {
                        self.stale = true;
                    }
                    return Err(DriverError::Device(write::refusal(code)));
                }
            }
        }
        Err(DriverError::Link(
            "the PLC's program changed twice while being written".into(),
        ))
    }
}

/// The PLC's address, an IPv4 one first, as TwinCAT routes go by it.
async fn resolve(addr: &str) -> Result<SocketAddr, DriverError> {
    let found: Vec<SocketAddr> = tokio::net::lookup_host(addr)
        .await
        .map_err(|e| DriverError::Link(format!("could not find {addr}: {e}")))?
        .collect();
    found
        .iter()
        .find(|a| a.is_ipv4())
        .or(found.first())
        .copied()
        .ok_or_else(|| DriverError::Link(format!("{addr} has no address")))
}

/// How the ADS gateway reads points: a symbol's name, typed by the PLC,
/// or an index group and offset, typed by the point.
pub struct AdsSources;

impl Sources for AdsSources {
    fn resolve(
        &self,
        point: &PointConfig,
        kind: Option<Kind>,
        _access: Access,
    ) -> Result<Option<Kind>, String> {
        let source = Source::parse(&point.source)?;
        if point.order.is_some() {
            return Err(
                "a TwinCAT value is little endian, as the PLC keeps it: give no order".into(),
            );
        }
        if let Some(kind @ (Kind::Bcd16 | Kind::Bcd32)) = kind {
            return Err(format!("{} is for register devices", kind.name()));
        }
        match (source, kind) {
            (Source::Raw { .. }, None) => Err(format!(
                "{} is a location: give the point a type",
                point.source.trim()
            )),
            (Source::Raw { .. }, Some(Kind::String(0))) => Err(format!(
                "{} is a location: give the string's length in bytes, its ending zero among them",
                point.source.trim()
            )),
            (_, kind) => Ok(kind),
        }
    }
}

#[cfg(test)]
mod tests;
