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

mod dbc;
mod link;
mod settings;
mod signal;
pub mod slcan;

use async_trait::async_trait;
use clasp_core::Value;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::time::{Duration, Instant};

use crate::config::Device;
use crate::datatype::Kind;
use crate::driver::{Driver, DriverError, Reading, Sources};
use crate::point::{Access, PointConfig};
pub use dbc::{frame_id, Database, FrameId, Source};
pub use link::{Frame, Heard};
use link::{Link, SENT_WAIT};
pub use settings::{Interface, Settings, OPTIONS};
use signal::Mux;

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

/// A gateway's link to one bus.
pub struct CanDriver {
    settings: Settings,
    points: Vec<Source>,
    frames: HashMap<FrameId, Seen>,
    last: Vec<Option<Value>>,
    link: Option<Link>,
    pending: Vec<(usize, Reading)>,
}

impl CanDriver {
    pub fn new(settings: Settings, device: &Device) -> Result<CanDriver, String> {
        let dbc = settings.dbc.as_deref();
        let mut points = Vec::new();
        let mut frames: HashMap<FrameId, Seen> = HashMap::new();
        for (index, point) in device.points.iter().enumerate() {
            let source = Source::parse(&point.source, dbc)?;
            if source.len > 8 {
                return Err(format!(
                    "{}: a {} byte frame is CAN FD, which is not taken yet",
                    point.source, source.len
                ));
            }
            let message = dbc.and_then(|d| d.messages.iter().find(|m| m.frame == source.frame));
            let seen = frames.entry(source.frame).or_insert_with(|| Seen {
                points: Vec::new(),
                switch: message.and_then(|m| {
                    m.signals
                        .iter()
                        .find(|s| s.mux == Mux::Switch)
                        .map(|s| s.layout.clone())
                }),
                data: None,
                heard: None,
                stale_after: settings.stale_after(message.and_then(|m| m.cycle_ms)),
                stale: false,
            });
            if point.access.readable() {
                seen.points.push(index);
            }
            points.push(source);
        }
        Ok(CanDriver {
            last: vec![None; points.len()],
            settings,
            points,
            frames,
            link: None,
            pending: Vec::new(),
        })
    }

    /// The readings a frame gives, and what it says of its message.
    fn heard(&mut self, frame: &Frame, out: &mut Vec<(usize, Reading)>) {
        if frame.remote {
            return;
        }
        let Some(seen) = self.frames.get_mut(&frame.id) else {
            return;
        };
        seen.data = Some(frame.data.clone());
        seen.heard = Some(Instant::now());
        seen.stale = false;
        let switch = seen.switch.as_ref().and_then(|l| l.bits(&frame.data));
        for &index in &seen.points {
            let signal = &self.points[index].signal;
            if let Mux::When(n) = signal.mux {
                if switch != Some(n) {
                    continue;
                }
            }
            let reading = match signal.decode(&frame.data) {
                Some(value) => {
                    self.last[index] = Some(value.clone());
                    Reading::Good(value)
                }
                None => Reading::Bad(format!(
                    "the frame has {} bytes, too few for the signal",
                    frame.data.len()
                )),
            };
            out.push((index, reading));
        }
    }

    /// Points of messages not heard for longer than they should be.
    fn check_stale(&mut self, out: &mut Vec<(usize, Reading)>) {
        let now = Instant::now();
        for seen in self.frames.values_mut() {
            let (Some(after), Some(heard)) = (seen.stale_after, seen.heard) else {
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
        }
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
        let tick = self.stale_tick();
        loop {
            let link = self
                .link
                .as_mut()
                .ok_or_else(|| DriverError::Link("not connected".into()))?;
            let heard = match tick {
                Some(every) => tokio::select! {
                    heard = link.recv() => Some(heard),
                    _ = tokio::time::sleep(every) => None,
                },
                None => Some(link.recv().await),
            };
            match heard {
                Some(Ok(Heard::Frame(frame))) => self.heard(&frame, out),
                Some(Ok(_)) => {}
                Some(Err(e)) => return Err(DriverError::Link(e)),
                None => self.check_stale(out),
            }
            if tick.is_some() {
                self.check_stale(out);
            }
            if !out.is_empty() {
                return Ok(());
            }
        }
    }

    async fn write(&mut self, index: usize, value: &Value) -> Result<(), DriverError> {
        let source = self.points[index].clone();
        let bits = source.signal.encode(value).map_err(DriverError::Device)?;
        let seen = self
            .frames
            .get(&source.frame)
            .ok_or_else(|| DriverError::Device("no such message".into()))?;
        let mut data = seen.data.clone().unwrap_or_default();
        data.resize(source.len.max(data.len()), 0);
        source.signal.layout.put(&mut data, bits);
        if let (Mux::When(n), Some(switch)) = (source.signal.mux, seen.switch.as_ref()) {
            switch.put(&mut data, n);
        }
        let frame = Frame {
            id: source.frame,
            data,
            remote: false,
        };
        let link = self
            .link
            .as_mut()
            .ok_or_else(|| DriverError::Link("not connected".into()))?;
        let wait = link.send(&frame).await.map_err(DriverError::Link)?;
        if wait {
            // Frames heard before the adapter's answer are kept for changes().
            let mut heard = Vec::new();
            let deadline = Instant::now() + SENT_WAIT.max(self.settings.timeout / 4);
            let answer = loop {
                match tokio::time::timeout_at(deadline, link.recv()).await {
                    Err(_) => break Err(DriverError::Link("the adapter did not say whether the frame went".into())),
                    Ok(Err(e)) => break Err(DriverError::Link(e)),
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
        self.heard(&frame, &mut readings);
        self.pending.append(&mut readings);
        Ok(())
    }
}

/// How the CAN gateway reads points: signals, typed by their layout and
/// value table.
pub struct CanSources {
    pub dbc: Option<Arc<Database>>,
}

impl Sources for CanSources {
    fn resolve(
        &self,
        point: &PointConfig,
        kind: Option<Kind>,
        _access: Access,
    ) -> Result<Option<Kind>, String> {
        if point.order.is_some() {
            return Err(
                "a signal's byte order is its layout's (@1 Intel, @0 Motorola): it takes no order"
                    .into(),
            );
        }
        let source = Source::parse(&point.source, self.dbc.as_deref())?;
        Ok(kind.or(Some(source.signal.kind())))
    }
}

/// The unit of a point's signal, from the DBC.
pub fn unit_of(source: &str, dbc: Option<&Database>) -> Option<String> {
    Source::parse(source, dbc)
        .ok()
        .map(|s| s.signal.unit)
        .filter(|u| !u.is_empty())
}

/// The options with every DBC signal as a point when none are listed.
pub fn with_dbc_points(options: &serde_json::Value, dbc: Option<&Database>) -> serde_json::Value {
    let mut options = options.clone();
    let Some(dbc) = dbc else {
        return options;
    };
    if let serde_json::Value::Object(map) = &mut options {
        let listed = map
            .get("points")
            .is_some_and(|p| p.as_array().is_some_and(|a| !a.is_empty()))
            || map.contains_key("points_csv");
        if !listed {
            let points: Vec<_> = dbc.points();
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
