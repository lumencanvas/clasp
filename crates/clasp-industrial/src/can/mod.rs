//! CAN buses, with signals from a DBC file: through a serial slcan adapter
//! (CANable, USBtin, CANUSB and the like), one behind a TCP serial server,
//! or a SocketCAN interface on Linux.
//!
//! A point is a signal: `Message.Signal` of the DBC file given as `dbc`,
//! or one written as a DBC does, `0x123 8|16@1- (0.1,0)`. With a DBC file
//! and no points, every signal is a point. The gateway listens to the bus,
//! so nothing is polled, and a message not heard for three times its DBC
//! cycle time makes its points uncertain. A write sends the signal's
//! message once, with the message's other signals as last heard.
//!
//! On a J1939 bus (see [`j1939`]) messages are matched by parameter group
//! from any source address, long ones are put back together, and the
//! gateway reads trouble codes, the VIN and the nodes on the bus itself.

pub mod canopen;
mod dbc;
pub mod j1939;
mod link;
mod settings;
mod signal;
pub mod slcan;
mod target;

use async_trait::async_trait;
use clasp_core::Value;
use std::collections::{BTreeMap, HashMap};
use tokio::time::{Duration, Instant};

use crate::config::Device;
use crate::datatype::Kind;
use crate::driver::{Driver, DriverError, Reading, Sources};
use crate::point::{Access, PointConfig};
pub use dbc::{frame_id, Database, FrameId, Source};
pub use link::{Frame, Heard};
use link::{Link, SENT_WAIT};
pub use settings::{Interface, Settings, J1939, J1939_OPTIONS, OPTIONS};
use signal::Mux;
use target::{Key, Point, Target};

/// What the gateway knows of one message on the bus.
struct Seen {
    /// The readable points in it.
    points: Vec<usize>,
    /// Its multiplexer switch, if it has one.
    switch: Option<signal::Layout>,
    data: Option<Vec<u8>>,
    heard: Option<Instant>,
    stale_after: Option<Duration>,
    stale: bool,
}

/// A J1939 request the gateway sends.
struct Ask {
    pgn: u32,
    from: u8,
    every: Option<Duration>,
    next: Option<Instant>,
}

/// A gateway's link to one bus.
pub struct CanDriver {
    settings: Settings,
    points: Vec<Point>,
    frames: HashMap<Key, Seen>,
    last: Vec<Option<Value>>,
    /// A J1939 point of every source address: each one's last value.
    each: HashMap<usize, BTreeMap<u8, (Value, Instant)>>,
    assembler: j1939::Assembler,
    asks: Vec<Ask>,
    /// Frames sent whose answer from the adapter has not come yet.
    owed: usize,
    refused_said: bool,
    link: Option<Link>,
    pending: Vec<(usize, Reading)>,
}

impl CanDriver {
    pub fn new(settings: Settings, device: &Device) -> Result<CanDriver, String> {
        let dbc = settings.dbc.clone();
        let mut points = Vec::new();
        let mut frames: HashMap<Key, Seen> = HashMap::new();
        let mut asks: Vec<Ask> = Vec::new();
        for (index, config) in device.points.iter().enumerate() {
            let point = Point::parse(&config.source, &settings)?;
            let (switch, cycle) = match &point.target {
                Target::Signal(source) => {
                    let message = dbc
                        .as_deref()
                        .and_then(|d| d.messages.iter().find(|m| m.frame == source.frame));
                    (
                        message.and_then(|m| {
                            m.signals
                                .iter()
                                .find(|s| s.mux == Mux::Switch)
                                .map(|s| s.layout.clone())
                        }),
                        message.and_then(|m| m.cycle_ms),
                    )
                }
                Target::Special(special) => (None, special.cycle_ms()),
            };
            let seen = frames.entry(point.key).or_insert_with(|| Seen {
                points: Vec::new(),
                switch,
                data: None,
                heard: None,
                stale_after: settings.stale_after(cycle),
                stale: false,
            });
            if config.access.readable() {
                seen.points.push(index);
            }
            if let Some(j) = &settings.j1939 {
                if let Some((pgn, from, again)) = point.ask(j.address) {
                    if !asks.iter().any(|a| a.pgn == pgn) {
                        asks.push(Ask {
                            pgn,
                            from,
                            every: again.then_some(j.request_every),
                            next: None,
                        });
                    }
                }
            }
            points.push(point);
        }
        if settings.listen_only && !asks.is_empty() {
            return Err(
                "VIN, nodes, DM2 and requested points ask the bus for their messages, which listen_only does not allow"
                    .into(),
            );
        }
        Ok(CanDriver {
            last: vec![None; points.len()],
            settings,
            points,
            frames,
            each: HashMap::new(),
            assembler: j1939::Assembler::default(),
            asks,
            owed: 0,
            refused_said: false,
            link: None,
            pending: Vec::new(),
        })
    }

    /// The readings a frame gives.
    fn heard(&mut self, frame: &Frame, out: &mut Vec<(usize, Reading)>) {
        if frame.remote {
            return;
        }
        if self.settings.j1939.is_none() || !frame.id.extended {
            self.message(&[Key::Frame(frame.id)], None, &frame.data, out);
            return;
        }
        let id = j1939::Id::split(frame.id.id);
        let (pgn, sa, whole);
        let data = if id.pgn == j1939::TP_CM || id.pgn == j1939::TP_DT {
            let Some(w) = self.assembler.take(id, &frame.data, Instant::now()) else {
                return;
            };
            (pgn, sa, whole) = (w.pgn, w.sa, w.data);
            &whole[..]
        } else {
            (pgn, sa) = (id.pgn, id.sa);
            &frame.data[..]
        };
        self.message(
            &[Key::Pgn(pgn, Some(sa)), Key::Pgn(pgn, None)],
            Some(sa),
            data,
            out,
        );
    }

    /// The readings a message gives, for the points of each key it is.
    fn message(
        &mut self,
        keys: &[Key],
        sa: Option<u8>,
        data: &[u8],
        out: &mut Vec<(usize, Reading)>,
    ) {
        let now = Instant::now();
        let j1939 = self.settings.j1939.is_some();
        for key in keys {
            let Some(seen) = self.frames.get_mut(key) else {
                continue;
            };
            seen.data = Some(data.to_vec());
            seen.heard = Some(now);
            seen.stale = false;
            let switch = seen.switch.as_ref().and_then(|l| l.bits(data));
            for &index in &seen.points {
                let reading = match &self.points[index].target {
                    Target::Signal(source) => {
                        let signal = &source.signal;
                        if let Mux::When(n) = signal.mux {
                            if switch != Some(n) {
                                continue;
                            }
                        }
                        match j1939.then(|| j1939::flag(signal, data)).flatten() {
                            Some(why) => Reading::Bad(why.into()),
                            None => match signal.decode(data) {
                                Some(value) => Reading::Good(value),
                                None => Reading::Bad(format!(
                                    "the frame has {} bytes, too few for the signal",
                                    data.len()
                                )),
                            },
                        }
                    }
                    Target::Special(special) => {
                        if *special == j1939::Special::Nodes && sa == Some(j1939::NULL) {
                            continue;
                        }
                        let Some(value) = special.decode(data) else {
                            continue;
                        };
                        match (key, sa) {
                            (Key::Pgn(_, None), Some(sa)) if special.by_address() => {
                                let each = self.each.entry(index).or_default();
                                each.insert(sa, (value, now));
                                Reading::Good(j1939::by_address(each))
                            }
                            _ => Reading::Good(value),
                        }
                    }
                };
                if let Reading::Good(value) = &reading {
                    self.last[index] = Some(value.clone());
                }
                out.push((index, reading));
            }
        }
    }

    /// Points of messages not heard for longer than they should be; and
    /// a source address gone quiet is taken out of a point of every one.
    fn check_stale(&mut self, out: &mut Vec<(usize, Reading)>) {
        let now = Instant::now();
        for seen in self.frames.values_mut() {
            let Some(after) = seen.stale_after else {
                continue;
            };
            for &index in &seen.points {
                let Some(each) = self.each.get_mut(&index) else {
                    continue;
                };
                let before = each.len();
                each.retain(|_, (_, at)| now.duration_since(*at) <= after);
                if each.len() != before && !each.is_empty() {
                    let value = j1939::by_address(each);
                    self.last[index] = Some(value.clone());
                    out.push((index, Reading::Good(value)));
                }
            }
            let Some(heard) = seen.heard else {
                continue;
            };
            if seen.stale || now.duration_since(heard) <= after {
                continue;
            }
            seen.stale = true;
            for &index in &seen.points {
                if let Some(value) = self.last[index].clone() {
                    out.push((
                        index,
                        Reading::Uncertain(
                            value,
                            format!(
                                "its message has not been heard for {} ms",
                                after.as_millis()
                            ),
                        ),
                    ));
                }
            }
        }
    }

    /// How often to look for messages gone quiet.
    fn stale_tick(&self) -> Option<Duration> {
        self.frames
            .values()
            .filter_map(|s| s.stale_after)
            .min()
            .map(|d| (d / 2).max(Duration::from_millis(20)))
    }

    /// When to stop waiting for frames: to look for quiet messages, or to
    /// ask for one.
    fn wake(&self) -> Option<Instant> {
        let tick = self.stale_tick().map(|t| Instant::now() + t);
        let ask = self.asks.iter().filter_map(|a| a.next).min();
        match (tick, ask) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// Sends the requests that are due.
    async fn ask_due(&mut self) -> Result<(), DriverError> {
        let now = Instant::now();
        for ask in &mut self.asks {
            if ask.next.is_none_or(|next| next > now) {
                continue;
            }
            let link = self
                .link
                .as_mut()
                .ok_or_else(|| DriverError::Link("not connected".into()))?;
            if link
                .send(&j1939::request(ask.pgn, ask.from))
                .await
                .map_err(DriverError::Link)?
            {
                self.owed += 1;
            }
            ask.next = ask.every.map(|every| now + every);
        }
        Ok(())
    }
}

#[async_trait]
impl Driver for CanDriver {
    fn describe(&self) -> String {
        self.settings.describe()
    }

    async fn connect(&mut self) -> Result<(), DriverError> {
        let link = tokio::time::timeout(self.settings.timeout * 2, Link::open(&self.settings))
            .await
            .map_err(|_| DriverError::Link(format!("{} did not open", self.describe())))?
            .map_err(DriverError::Link)?;
        for seen in self.frames.values_mut() {
            seen.heard = None;
            seen.stale = false;
            // What a frame held before the bus went away is not what it
            // holds now: a write must not send it again.
            seen.data = None;
        }
        let now = Instant::now();
        for ask in &mut self.asks {
            ask.next = Some(now);
        }
        self.each.clear();
        self.assembler.clear();
        self.owed = 0;
        self.refused_said = false;
        self.link = Some(link);
        Ok(())
    }

    async fn disconnect(&mut self) {
        self.link = None;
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
        if !self.pending.is_empty() {
            out.append(&mut self.pending);
            return Ok(());
        }
        let watching = self.stale_tick().is_some();
        loop {
            self.ask_due().await?;
            let wake = self.wake();
            let link = self
                .link
                .as_mut()
                .ok_or_else(|| DriverError::Link("not connected".into()))?;
            let heard = match wake {
                Some(at) => tokio::select! {
                    heard = link.recv() => Some(heard),
                    _ = tokio::time::sleep_until(at) => None,
                },
                None => Some(link.recv().await),
            };
            match heard {
                Some(Ok(Heard::Frame(frame))) => self.heard(&frame, out),
                Some(Ok(Heard::Sent)) => self.owed = self.owed.saturating_sub(1),
                Some(Ok(Heard::Refused)) => {
                    self.owed = self.owed.saturating_sub(1);
                    if !self.refused_said {
                        self.refused_said = true;
                        tracing::warn!(
                            "{}: the adapter did not send a request: the bus may be off",
                            self.settings.describe()
                        );
                    }
                }
                Some(Ok(Heard::Ok)) | None => {}
                Some(Err(e)) => return Err(DriverError::Link(e)),
            }
            if watching {
                self.check_stale(out);
            }
            if !out.is_empty() {
                return Ok(());
            }
        }
    }

    async fn write(&mut self, index: usize, value: &Value) -> Result<(), DriverError> {
        if self.settings.listen_only {
            return Err(DriverError::Device(
                "the bus is listened to only (listen_only): nothing is sent".into(),
            ));
        }
        let point = self.points[index].clone();
        let (Target::Signal(source), Some(id)) = (&point.target, point.send) else {
            return Err(DriverError::Device("it is read only".into()));
        };
        if source.len > 8 {
            return Err(DriverError::Device(format!(
                "its message is {} bytes, longer than a frame; sending one through the transport protocol is not done yet",
                source.len
            )));
        }
        let bits = source.signal.encode(value).map_err(DriverError::Device)?;
        let seen = self
            .frames
            .get(&point.key)
            .ok_or_else(|| DriverError::Device("no such message".into()))?;
        // A J1939 message never heard starts as not available, all ones.
        let fill = if self.settings.j1939.is_some() {
            0xFF
        } else {
            0
        };
        // The rest of the frame is as last heard, but only for the same
        // page of a multiplexed message: another page's bits are not this
        // one's. A frame of the transport protocol is not one to reuse.
        let same_page = match (
            source.signal.mux,
            seen.switch.as_ref(),
            seen.data.as_deref(),
        ) {
            (Mux::When(n), Some(switch), Some(data)) => switch.bits(data) == Some(n),
            _ => true,
        };
        let mut data = match &seen.data {
            Some(d) if same_page && d.len() <= 8 => d.clone(),
            _ => Vec::new(),
        };
        // As long as the message says, and never shorter than its signal.
        let size = source
            .len
            .max(data.len())
            .max(source.signal.layout.bytes())
            .min(8);
        data.resize(size, fill);
        if !source.signal.layout.fits(data.len()) {
            return Err(DriverError::Device(format!(
                "its signal does not fit its {} byte frame",
                data.len()
            )));
        }
        source.signal.layout.put(&mut data, bits);
        if let (Mux::When(n), Some(switch)) = (source.signal.mux, seen.switch.as_ref()) {
            switch.put(&mut data, n);
        }
        let frame = Frame {
            id,
            data,
            remote: false,
        };
        let link = self
            .link
            .as_mut()
            .ok_or_else(|| DriverError::Link("not connected".into()))?;
        let wait = link.send(&frame).await.map_err(DriverError::Link)?;
        if wait {
            // Answers owed to requests sent before come first, and frames
            // heard before the answer are kept for changes().
            let mut heard = Vec::new();
            let deadline = Instant::now() + SENT_WAIT.max(self.settings.timeout / 4);
            let answer = loop {
                match tokio::time::timeout_at(deadline, link.recv()).await {
                    Err(_) => break Err(DriverError::Link("the adapter did not say whether the frame went".into())),
                    Ok(Err(e)) => break Err(DriverError::Link(e)),
                    Ok(Ok(Heard::Sent | Heard::Refused)) if self.owed > 0 => self.owed -= 1,
                    Ok(Ok(Heard::Sent)) => break Ok(()),
                    Ok(Ok(Heard::Refused)) => {
                        break Err(DriverError::Device(
                            "the adapter did not send the frame: the bus may be off, or the adapter listening only".into(),
                        ))
                    }
                    Ok(Ok(Heard::Frame(f))) => heard.push(f),
                    Ok(Ok(Heard::Ok)) => {}
                }
            };
            let mut readings = Vec::new();
            for f in &heard {
                self.heard(f, &mut readings);
            }
            self.pending.append(&mut readings);
            answer?;
        }
        // The bus does not give a sender its own frame back: what was sent
        // is what its message's points now are.
        let mut readings = Vec::new();
        self.message(&[point.key], None, &frame.data, &mut readings);
        self.pending.append(&mut readings);
        Ok(())
    }
}

/// How the CAN gateway reads points: signals, typed by their layout and
/// value table, and the J1939 messages it reads by itself, untyped.
pub struct CanSources {
    pub settings: Settings,
}

impl Sources for CanSources {
    fn resolve(
        &self,
        point: &PointConfig,
        kind: Option<Kind>,
        access: Access,
    ) -> Result<Option<Kind>, String> {
        if point.order.is_some() {
            return Err(
                "a signal's byte order is its layout's (@1 Intel, @0 Motorola): it takes no order"
                    .into(),
            );
        }
        match Point::parse(&point.source, &self.settings)?.target {
            Target::Signal(source) => Ok(kind.or(Some(source.signal.kind()))),
            Target::Special(special) if access.writable() => {
                Err(format!("{} is read only", special.name()))
            }
            Target::Special(_) => Ok(None),
        }
    }
}

/// The unit of a point's signal, from the DBC.
pub fn unit_of(source: &str, settings: &Settings) -> Option<String> {
    match Point::parse(source, settings).ok()?.target {
        Target::Signal(s) => Some(s.signal.unit).filter(|u| !u.is_empty()),
        Target::Special(_) => None,
    }
}

/// The options with every DBC signal as a point when none are listed,
/// and on a J1939 bus the active trouble codes too.
pub fn with_default_points(options: &serde_json::Value, settings: &Settings) -> serde_json::Value {
    let mut options = options.clone();
    if let serde_json::Value::Object(map) = &mut options {
        let listed = map
            .get("points")
            .is_some_and(|p| p.as_array().is_some_and(|a| !a.is_empty()))
            || map.contains_key("points_csv");
        if listed {
            return options;
        }
        let mut points = settings
            .dbc
            .as_deref()
            .map(Database::points)
            .unwrap_or_default();
        if settings.j1939.is_some() {
            points.push(PointConfig {
                name: "dm1".into(),
                source: "DM1".into(),
                description: Some(
                    "Active trouble codes and lamps, by the source address of each node".into(),
                ),
                ..Default::default()
            });
        }
        if !points.is_empty() {
            map.insert(
                "points".into(),
                serde_json::to_value(points).unwrap_or_default(),
            );
        }
    }
    options
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
