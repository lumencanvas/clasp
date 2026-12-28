//! IEC 61850 IEDs over MMS (protection relays, bay controllers, meters),
//! on the `iec61850-kit` crate.
//!
//! `iec61850` talks to the IED at `host` or `host:port` (102 unless given).
//! A point's source is an object reference with its functional constraint,
//! `IED1LD0/MMXU1.TotW.mag.f[MX]`, or the MMS name the IED lists,
//! `IED1LD0/MMXU1$MX$TotW$mag$f`. The IED gives each point's type, so a
//! point needs no `type`; a whole data object reads as a map of its parts.
//!
//! A status or measured value (`ST`, `MX`) carries its data object's
//! quality: invalid is a bad point, questionable or a detail such as old
//! data or substituted is an uncertain one.
//!
//! Each poll group is one read. With `reports`, the gateway enables those
//! report control blocks and asks each for a general interrogation; the
//! points their data sets carry then come by report, and the rest are
//! read. A buffered block (`BR`) takes up after the last entry heard when
//! the gateway connects again, so nothing reported meanwhile is lost.
//!
//! Writes go to settings and configuration (`SP`, `SE`, `SV`, `CF`, `DC`,
//! `BL`). A point under `CO` names a controllable object,
//! `IED1LD0/CSWI1.Pos[CO]`, and a write to it operates it as its
//! `ctlModel` says, select before operate and enhanced security among
//! them, with `originator` and `origin` as who and where it comes from.
//! A refused control says the IED's reason (`AddCause`).
//!
//! Options, beside the common ones: `reports` (a list of control blocks,
//! `IED1LD0/LLN0$BR$brcb01` or `IED1LD0/LLN0.urcbA[RP]`), `originator`
//! (`clasp`), `origin` (`remote`; `station`, `bay`, `maintenance`, or
//! `automatic-` one of the first three) and `timeout_ms` (5000).
//!
//! With `scl`, the text of the IED's SCL file (ICD, IID, CID or SCD), and
//! no points, the points are every member of the file's data sets and
//! every controllable object with its state, with units and descriptions
//! from the file; `ied` names the IED in a file of several.

mod browse;
mod link;
mod model;
mod scl;
mod settings;
mod source;
mod value;

use async_trait::async_trait;
use clasp_core::Value;
use iec61850_kit::common::{Fc, Quality};
use std::collections::{HashMap, HashSet};
use tokio::sync::mpsc;

use crate::config::Device;
use crate::datatype::Kind;
use crate::driver::{Driver, DriverError, Reading, Sources};
use crate::point::{Access, PointConfig};
pub use browse::browse;
use link::{Heard, Link};
use model::{Known, Learned, Reporting, Wanted};
pub use scl::read as scl_points;
pub use settings::{Rcb, Settings, OPTIONS, PORT};

/// `options` with the points of its `scl` file when it lists none.
pub fn with_scl_points(options: &serde_json::Value) -> Result<serde_json::Value, String> {
    let mut options = options.clone();
    let serde_json::Value::Object(map) = &mut options else {
        return Ok(options);
    };
    let Some(xml) = map
        .get("scl")
        .and_then(|v| v.as_str())
        .filter(|x| !x.trim().is_empty())
    else {
        return Ok(options);
    };
    let ied = map.get("ied").and_then(|v| v.as_str());
    let points = scl::read(xml, ied)?;
    let listed = map
        .get("points")
        .is_some_and(|p| p.as_array().is_some_and(|a| !a.is_empty()))
        || map.contains_key("points_csv");
    if !listed {
        if points.is_empty() {
            return Err("scl: the file has no data sets or controls to make points of".into());
        }
        map.insert(
            "points".into(),
            serde_json::to_value(points).unwrap_or_default(),
        );
    }
    Ok(options)
}
pub use source::Source;
use value::{from_mms, pick, quality, reading, to_mms};

/// The most names one read asks for.
const MOST_READ: usize = 64;

/// An IED for the gateway.
pub struct Iec61850Driver {
    settings: Settings,
    wanted: Vec<Wanted>,
    /// The readable points of each poll group.
    groups: Vec<Vec<usize>>,
    link: Option<Link>,
    heard: mpsc::UnboundedReceiver<Heard>,
    to: mpsc::UnboundedSender<Heard>,
    known: Vec<Known>,
    reports: Vec<Reporting>,
    /// Points whose value, and quality if they have one, come by report.
    reported: Vec<bool>,
    /// Points a report has carried since connecting: read until then.
    heard_once: Vec<bool>,
    /// Each point's last value and quality, to put a report's together.
    last: Vec<(Option<Value>, Option<Quality>)>,
    /// The last entry heard from each buffered block.
    entries: HashMap<String, Vec<u8>>,
}

impl Iec61850Driver {
    /// A driver for `device`'s points.
    pub fn new(settings: Settings, device: &Device) -> Result<Iec61850Driver, String> {
        let wanted = device
            .points
            .iter()
            .map(|p| {
                let source =
                    Source::parse(&p.source).map_err(|e| format!("point {:?}: {e}", p.name))?;
                Ok(Wanted {
                    readable: p.access.readable() && !source.is_control(),
                    source,
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        let mut groups = vec![Vec::new(); device.groups.len().max(1)];
        for (i, p) in device.points.iter().enumerate() {
            if wanted[i].readable {
                if let Some(group) = groups.get_mut(p.group) {
                    group.push(i);
                }
            }
        }
        let (to, heard) = mpsc::unbounded_channel();
        let n = wanted.len();
        Ok(Iec61850Driver {
            settings,
            wanted,
            groups,
            link: None,
            heard,
            to,
            known: vec![Known::default(); n],
            reports: Vec::new(),
            reported: vec![false; n],
            heard_once: vec![false; n],
            last: vec![(None, None); n],
            entries: HashMap::new(),
        })
    }

    fn link(&self) -> Result<&Link, DriverError> {
        self.link
            .as_ref()
            .ok_or_else(|| DriverError::Link("not connected".into()))
    }

    /// Take what learning found.
    fn learned(&mut self, learned: Learned) {
        self.known = learned.points;
        self.reports = learned.reports;
        self.reported = vec![false; self.wanted.len()];
        self.heard_once = vec![false; self.wanted.len()];
        let mut value = HashSet::new();
        let mut quality = HashSet::new();
        for place in self.reports.iter().flat_map(|r| &r.places) {
            if place.quality {
                quality.insert(place.point);
            } else {
                value.insert(place.point);
            }
        }
        for &i in &value {
            self.reported[i] = self.known[i].quality.is_none() || quality.contains(&i);
        }
        let by_report = self.reported.iter().filter(|r| **r).count();
        tracing::info!(
            "iec61850 {}: {} of {} points by report from {} control blocks",
            self.settings.addr,
            by_report,
            self.wanted.iter().filter(|w| w.readable).count(),
            self.reports.len()
        );
    }

    /// The readings a report gives.
    fn report(&mut self, report: &iec61850_kit::client::Report, out: &mut Vec<(usize, Reading)>) {
        let Some(r) = self.reports.iter().position(|r| {
            r.rpt_id == report.rpt_id || report.data_set.as_deref() == Some(r.data_set.as_str())
        }) else {
            tracing::debug!(
                "iec61850 {}: a report of {} not asked for",
                self.settings.addr,
                report.rpt_id
            );
            return;
        };
        let reporting = &self.reports[r];
        if let Some(entry) = &report.entry_id {
            self.entries
                .insert(reporting.reference.clone(), entry.clone());
        }
        let mut touched = Vec::new();
        for entry in &report.entries {
            for place in reporting.places.iter().filter(|p| p.member == entry.index) {
                let Some(found) = pick(&entry.value, &place.steps) else {
                    continue;
                };
                let i = place.point;
                if place.quality {
                    self.last[i].1 = quality(found);
                } else {
                    self.last[i].0 = from_mms(found, self.known[i].spec.as_ref()).ok();
                }
                if !touched.contains(&i) {
                    touched.push(i);
                }
            }
        }
        for i in touched {
            self.heard_once[i] = true;
            if let (Some(v), q) = &self.last[i] {
                out.push((i, reading(v.clone(), *q)));
            }
        }
    }
}

#[async_trait]
impl Driver for Iec61850Driver {
    fn describe(&self) -> String {
        format!("iec61850 {}", self.settings.addr)
    }

    async fn connect(&mut self) -> Result<(), DriverError> {
        self.link = None;
        while self.heard.try_recv().is_ok() {}
        let link = Link::open(&self.settings.addr, self.settings.timeout, self.to.clone()).await?;
        let wanted = self.wanted.clone();
        let rcbs = self.settings.reports.clone();
        let entries = self.entries.clone();
        let learned = link
            .call(move |client| model::learn(client, &wanted, &rcbs, &entries))
            .await?;
        let listen = !learned.reports.is_empty();
        self.learned(learned);
        if listen {
            link.run(|conn| conn.listening = true).await?;
        }
        self.link = Some(link);
        Ok(())
    }

    async fn disconnect(&mut self) {
        // The thread lets the association go when this is its last sender.
        self.link = None;
    }

    async fn poll(
        &mut self,
        group: usize,
        out: &mut Vec<(usize, Reading)>,
    ) -> Result<(), DriverError> {
        let mut points = Vec::new();
        for &i in self.groups.get(group).map_or(&[][..], Vec::as_slice) {
            if self.reported[i] && self.heard_once[i] {
                continue;
            }
            match &self.known[i].missing {
                Some(why) => out.push((i, Reading::Bad(why.clone()))),
                None => points.push(i),
            }
        }
        if points.is_empty() {
            // Still there, when every point comes by report.
            return self.link()?.call(|c| c.status(false).map(|_| ())).await;
        }
        for chunk in points.chunks(MOST_READ / 2) {
            let mut names: Vec<(String, Fc)> = Vec::new();
            let mut at = Vec::new();
            for &i in chunk {
                let s = &self.wanted[i].source;
                at.push((names.len(), None));
                names.push((s.mms(), s.fc));
                if let Some(q) = &self.known[i].quality {
                    let n = at.len() - 1;
                    at[n].1 = Some(names.len());
                    names.push((q.clone(), s.fc));
                }
            }
            let results = self
                .link()?
                .call(move |c| {
                    let refs: Vec<(&str, Fc)> =
                        names.iter().map(|(n, f)| (n.as_str(), *f)).collect();
                    c.read_many_results(&refs)
                })
                .await?;
            for (&i, (v, q)) in chunk.iter().zip(at) {
                let q = q
                    .and_then(|q| results.get(q))
                    .and_then(|r| r.as_ref().ok())
                    .and_then(quality);
                let r = match results.get(v) {
                    Some(Ok(found)) => match from_mms(found, self.known[i].spec.as_ref()) {
                        Ok(value) => {
                            self.last[i] = (Some(value.clone()), q);
                            reading(value, q)
                        }
                        Err(why) => Reading::Bad(why),
                    },
                    Some(Err(e)) => Reading::Bad(e.to_string()),
                    None => Reading::Bad("the IED gave no value for it".into()),
                };
                out.push((i, r));
            }
        }
        Ok(())
    }

    async fn changes(&mut self, out: &mut Vec<(usize, Reading)>) -> Result<(), DriverError> {
        loop {
            match self.heard.recv().await {
                Some(Heard::Report(report)) => {
                    self.report(&report, out);
                    if !out.is_empty() {
                        return Ok(());
                    }
                }
                Some(Heard::Lost(why)) => return Err(DriverError::Link(why)),
                None => std::future::pending::<()>().await,
            }
        }
    }

    async fn write(&mut self, index: usize, raw: &Value) -> Result<(), DriverError> {
        let w = self
            .wanted
            .get(index)
            .ok_or_else(|| DriverError::Device("no such point".into()))?;
        let known = &self.known[index];
        if let Some(why) = &known.missing {
            return Err(DriverError::Device(why.clone()));
        }
        let Some(spec) = &known.spec else {
            return Err(DriverError::Device(
                "the IED did not say this point's type, so it is not written".into(),
            ));
        };
        let value = to_mms(spec, raw).map_err(DriverError::Device)?;
        let source = w.source.clone();
        if !source.is_control() {
            return self
                .link()?
                .call(move |c| c.write(&source.mms(), source.fc, &value))
                .await;
        }
        let model = known.model.unwrap_or_default();
        if model == iec61850_kit::client::ControlModel::StatusOnly {
            return Err(DriverError::Device(format!(
                "{} is status only: its ctlModel takes no control",
                source.shown()
            )));
        }
        let (originator, origin, timeout) = (
            self.settings.originator.clone(),
            self.settings.origin,
            self.settings.timeout,
        );
        self.link()?
            .call(move |c| {
                c.control(&source.reference())
                    .model(model)
                    .origin(origin, &originator)
                    .timeout(timeout)
                    .execute(&value)
                    .map(|_| ())
            })
            .await
    }
}

/// How IEC 61850 points are named and checked.
pub struct Iec61850Sources;

impl Sources for Iec61850Sources {
    fn resolve(
        &self,
        point: &PointConfig,
        kind: Option<Kind>,
        access: Access,
    ) -> Result<Option<Kind>, String> {
        let source = Source::parse(&point.source)?;
        if point.order.is_some() {
            return Err("an MMS value says its own encoding: give no order".into());
        }
        if let Some(kind @ (Kind::Bcd16 | Kind::Bcd32)) = kind {
            return Err(format!("{} is for register devices", kind.name()));
        }
        if source.is_control() && access != Access::Write {
            return Err(format!(
                "{} is a control: give it access write, and read its state from \
                 another point, such as {}/{}.{}.stVal[ST]",
                source.shown(),
                source.ld,
                source.ln,
                source.path[0]
            ));
        }
        if source.is_control() && source.path.len() > 1 {
            return Err(format!(
                "{} names a part of a control: name the object, {}/{}.{}[CO]",
                source.shown(),
                source.ld,
                source.ln,
                source.path[0]
            ));
        }
        if access.writable()
            && !source.is_control()
            && !matches!(
                source.fc,
                Fc::SP | Fc::SE | Fc::SV | Fc::CF | Fc::DC | Fc::BL
            )
        {
            return Err(format!(
                "{} is not written (functional constraint {}): settings are under SP, SE, SV, \
                 CF, DC or BL, and a control under CO",
                source.shown(),
                source.fc.as_str()
            ));
        }
        Ok(kind)
    }
}

#[cfg(test)]
mod tests;
