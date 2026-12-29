//! IEC 60870-5-104 telecontrol, as a controlling station (a master), on
//! the `iec60870` crate.
//!
//! A point is an information object address, under its station's common
//! address (`4001`, `2/4001`). The gateway starts data transfer, asks each
//! station for its values (a general interrogation), and takes what the
//! station sends by itself, so nothing is polled. A value's quality (IV,
//! NT, SB, BL, OV) becomes the point's: invalid is bad, the rest
//! uncertain. Counter readings (integrated totals), which a station sends
//! only when asked, are asked for once connected and, if set, every
//! `counter_interrogation_s`. A point that is written names its command
//! (`5001 single`, `6001 float`), with `sbo` to select before operating.

mod settings;
mod source;
mod value;

use async_trait::async_trait;
use iec60870::station::{CommandKind, Error as StationError, Event};
use iec60870::types::CounterInterrogation;
use iec60870::{CommonAddress, Ioa, Session, SessionEvent, SessionEvents};
use std::collections::{BTreeSet, HashMap};
use std::time::Duration;

use crate::config::Device;
use crate::datatype::Kind;
use crate::driver::{Driver, DriverError, Reading, Sources};
use crate::point::{Access, PointConfig};
pub use settings::{Settings, OPTIONS};
pub use source::Source;

/// A gateway's link to one outstation.
pub struct Iec104Driver {
    settings: Settings,
    points: Vec<(CommonAddress, Ioa, Option<CommandKind>, bool)>,
    by_address: HashMap<(u16, u32), Vec<usize>>,
    stations: BTreeSet<u16>,
    session: Option<(Session, SessionEvents)>,
    /// Asks for counter readings, which a station sends only when asked.
    counters: Option<tokio::task::JoinHandle<()>>,
}

impl Iec104Driver {
    pub fn new(settings: Settings, device: &Device) -> Result<Iec104Driver, String> {
        let mut points = Vec::new();
        let mut by_address: HashMap<(u16, u32), Vec<usize>> = HashMap::new();
        let mut stations = BTreeSet::new();
        for (index, point) in device.points.iter().enumerate() {
            let source = Source::parse(&point.source)?;
            let ca = source.station(settings.common_address);
            points.push((ca, source.ioa(), source.command, source.sbo));
            if point.access.readable() {
                by_address
                    .entry((ca.0, source.ioa))
                    .or_default()
                    .push(index);
                stations.insert(ca.0);
            }
        }
        Ok(Iec104Driver {
            settings,
            points,
            by_address,
            stations,
            session: None,
            counters: None,
        })
    }
}

/// A counter interrogation of each station, once now if `now` and then
/// every `period`; a station without counters refuses it, which is fine.
async fn read_counters(session: Session, stations: Vec<u16>, now: bool, period: Option<Duration>) {
    if !now {
        match period {
            Some(period) => tokio::time::sleep(period).await,
            None => return,
        }
    }
    loop {
        for ca in &stations {
            if let Err(e) = session
                .counter_interrogate(CommonAddress(*ca), CounterInterrogation::GENERAL)
                .await
            {
                tracing::debug!("counter interrogation of station {ca}: {e}");
            }
        }
        match period {
            Some(period) => tokio::time::sleep(period).await,
            None => return,
        }
    }
}

fn link(e: StationError) -> DriverError {
    match e {
        StationError::Disconnected(_) | StationError::NotStarted | StationError::Io(_) => {
            DriverError::Link(e.to_string())
        }
        other => DriverError::Device(other.to_string()),
    }
}

#[async_trait]
impl Driver for Iec104Driver {
    fn describe(&self) -> String {
        format!("iec104 {}", self.settings.addr)
    }

    async fn connect(&mut self) -> Result<(), DriverError> {
        let mut builder = Session::builder(&self.settings.addr);
        if self.settings.interrogate {
            for ca in &self.stations {
                builder = builder.interrogate(CommonAddress(*ca));
            }
        }
        if let Some(period) = self.settings.interrogation {
            builder = builder.interrogation_period(period);
        }
        let (session, mut events) = builder.spawn();
        let started = tokio::time::timeout(self.settings.timeout, async {
            loop {
                match events.next().await {
                    Some(SessionEvent::Connected { .. }) => return Ok(()),
                    Some(SessionEvent::Disconnected { reason, .. }) => {
                        return Err(DriverError::Link(reason.to_string()))
                    }
                    Some(_) => {}
                    None => return Err(DriverError::Link("the session stopped".into())),
                }
            }
        })
        .await
        .unwrap_or_else(|_| {
            Err(DriverError::Link(format!(
                "{} did not start data transfer",
                self.settings.addr
            )))
        });
        if let Err(e) = started {
            session.shutdown();
            return Err(e);
        }
        if self.settings.interrogate || self.settings.counter_interrogation.is_some() {
            self.counters = Some(tokio::spawn(read_counters(
                session.clone(),
                self.stations.iter().copied().collect(),
                self.settings.interrogate,
                self.settings.counter_interrogation,
            )));
        }
        self.session = Some((session, events));
        Ok(())
    }

    async fn disconnect(&mut self) {
        if let Some(task) = self.counters.take() {
            task.abort();
        }
        if let Some((session, _)) = self.session.take() {
            session.shutdown();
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
        loop {
            let Some((_, events)) = self.session.as_mut() else {
                return Err(DriverError::Link("not connected".into()));
            };
            match events.next().await {
                Some(SessionEvent::Station(Event::Point(point))) => {
                    let at = (point.common_address.0, point.ioa.0);
                    let reading = value::reading(&point.value);
                    for &index in self.by_address.get(&at).into_iter().flatten() {
                        out.push((index, reading.clone()));
                    }
                    if !out.is_empty() {
                        return Ok(());
                    }
                }
                Some(SessionEvent::Disconnected { reason, .. }) => {
                    return Err(DriverError::Link(reason.to_string()))
                }
                Some(SessionEvent::InterrogationFailed {
                    common_address,
                    error,
                }) => {
                    tracing::warn!(
                        "{}: interrogation of station {common_address} failed: {error}",
                        self.settings.addr
                    );
                }
                Some(_) => {}
                None => return Err(DriverError::Link("the session stopped".into())),
            }
        }
    }

    async fn write(&mut self, index: usize, raw: &clasp_core::Value) -> Result<(), DriverError> {
        let (ca, ioa, command, sbo) = self.points[index];
        let kind = command.ok_or_else(|| {
            DriverError::Device("the point names no command, such as 5001 single".into())
        })?;
        let command = value::command(kind, raw).map_err(DriverError::Device)?;
        let Some((session, _)) = self.session.as_ref() else {
            return Err(DriverError::Link("not connected".into()));
        };
        let sent = if sbo {
            session.select_and_execute(ca, ioa, command).await
        } else {
            session.command(ca, ioa, command).await
        };
        sent.map_err(link)
    }
}

/// How the IEC 104 gateway reads points: information objects, typed by
/// the station; a written point's command says its type.
pub struct Iec104Sources;

impl Sources for Iec104Sources {
    fn resolve(
        &self,
        point: &PointConfig,
        kind: Option<Kind>,
        access: Access,
    ) -> Result<Option<Kind>, String> {
        let source = Source::parse(&point.source)?;
        if point.order.is_some() {
            return Err("an IEC 104 value is typed by its station: it takes no order".into());
        }
        match (source.command, access.writable()) {
            (None, true) => Err(format!(
                "{source}: a written point names its command, such as {} single or {} float",
                source.ioa, source.ioa
            )),
            (Some(command), _) => Ok(kind.or(Some(value::kind(command)))),
            (None, false) => Ok(kind),
        }
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
