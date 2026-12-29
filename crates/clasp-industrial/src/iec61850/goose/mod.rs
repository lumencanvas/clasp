//! IEC 61850 GOOSE subscriptions: the status and trip messages IEDs
//! multicast on a substation's station or process bus.
//!
//! `iec61850-goose` listens on a network interface (`eth0`, `en0`), which
//! takes root or `CAP_NET_RAW` (on macOS, read access to `/dev/bpf*`), or
//! plays a capture file (`capture`, classic pcap) at the pace it was
//! recorded, to try a configuration away from the substation.
//!
//! A point is a member of the data set a GOOSE control block sends, by
//! its place: `BAY1LD0/LLN0$GO$gcbTrip[0]`, `[0.1]` for a part of a
//! structured member, and `q[2]` after it for the member holding its
//! quality. With `scl`, the station's SCD (or an IED's ICD or CID) and no
//! points, the points are the members of every GOOSE data set in the file
//! (`ied` names one IED), named as the file names them, and each stream's
//! MAC address, APPID and configuration revision come from it too; a
//! stream the options do not address is learned from the first frame
//! carrying its control block's name.
//!
//! A stream's points are bad when it goes unheard past the time allowed
//! to live its last frame gave, when its configuration revision is not
//! the one expected (its members may have moved), and while its publisher
//! says it needs commissioning; a point whose quality is invalid is bad,
//! questionable uncertain, and so is everything a test (simulated) stream
//! sends when `simulation` lets one in. Frames out of order, states
//! missed and frames refused are counted in `_status`. GOOSE is listened
//! to here and never sent: a write is refused.

mod browse;
mod link;
mod member;
mod scl;
mod settings;

use async_trait::async_trait;
use clasp_core::Value;
use iec61850_kit::proto::data::Value as Mms;
use iec61850_kit::proto::goose::SubscriptionKey;
use serde_json::Value as Json;

use super::value::{from_mms, pick, quality, reading};
use crate::config::Device;
use crate::datatype::Kind;
use crate::driver::{Driver, DriverError, Reading, Sources};
use crate::point::{Access, PointConfig};
pub use browse::browse;
use link::{Counted, Heard, Listening, Wanted};
pub use member::Member;
pub use scl::{read as read_scl, FromScl};
pub use settings::{Settings, Stream, OPTIONS};

/// `options` with the points of its `scl` file when it lists none, and
/// the file's streams where the options do not address them.
pub fn with_scl(options: &Json) -> Result<Json, String> {
    let mut options = options.clone();
    let Json::Object(map) = &mut options else {
        return Ok(options);
    };
    let Some(xml) = map
        .get("scl")
        .and_then(Json::as_str)
        .filter(|x| !x.trim().is_empty())
    else {
        return Ok(options);
    };
    let read = scl::read(xml, map.get("ied").and_then(Json::as_str))?;
    let mut streams = match map.get("streams") {
        Some(Json::Array(given)) => given.clone(),
        _ => Vec::new(),
    };
    let given = |gocb: &Json| {
        streams.iter().any(|s| {
            s.get("gocb")
                .and_then(Json::as_str)
                .and_then(member::control_block)
                .as_deref()
                == gocb.as_str()
        })
    };
    let more: Vec<Json> = read
        .streams
        .into_iter()
        .filter(|s| !given(&s["gocb"]))
        .collect();
    streams.extend(more);
    if !streams.is_empty() {
        map.insert("streams".into(), Json::Array(streams));
    }
    let listed = map
        .get("points")
        .is_some_and(|p| p.as_array().is_some_and(|a| !a.is_empty()))
        || map.contains_key("points_csv");
    if !listed {
        if read.points.is_empty() {
            return Err("scl: the file has no GOOSE data sets to make points of".into());
        }
        map.insert(
            "points".into(),
            serde_json::to_value(read.points).unwrap_or_default(),
        );
    }
    Ok(options)
}

/// A GOOSE listener for the gateway.
pub struct GooseDriver {
    settings: Settings,
    members: Vec<Member>,
    /// Each stream's control block, its address if known, and its points.
    streams: Vec<(String, Option<SubscriptionKey>, Vec<usize>)>,
    listening: Option<Listening>,
    heard: Vec<bool>,
    /// When a stream not heard by then has its points bad.
    wait_until: Option<tokio::time::Instant>,
    counted: Counted,
}

impl GooseDriver {
    pub fn new(settings: Settings, device: &Device) -> Result<GooseDriver, String> {
        let members = device
            .points
            .iter()
            .map(|p| Member::parse(&p.source).map_err(|e| format!("point {:?}: {e}", p.name)))
            .collect::<Result<Vec<_>, String>>()?;
        let mut streams: Vec<(String, Option<SubscriptionKey>, Vec<usize>)> = Vec::new();
        for (i, m) in members.iter().enumerate() {
            match streams.iter_mut().find(|(gocb, _, _)| *gocb == m.gocb) {
                Some((_, _, points)) => points.push(i),
                None => {
                    let key = settings.stream(&m.gocb).and_then(|s| {
                        Some(SubscriptionKey {
                            dst: s.mac?,
                            appid: s.appid?,
                            gocb_ref: m.gocb.clone(),
                        })
                    });
                    streams.push((m.gocb.clone(), key, vec![i]));
                }
            }
        }
        let n = streams.len();
        Ok(GooseDriver {
            settings,
            members,
            streams,
            listening: None,
            heard: vec![false; n],
            wait_until: None,
            counted: Counted::default(),
        })
    }

    /// The readings stream `s` gives with `values`.
    fn state(
        &self,
        s: usize,
        values: &[Mms],
        simulated: bool,
        commissioning: bool,
        out: &mut Vec<(usize, Reading)>,
    ) {
        let (gocb, _, points) = &self.streams[s];
        for &i in points {
            let member = &self.members[i];
            let r = if commissioning {
                Reading::Bad(format!(
                    "{gocb} says it needs commissioning (ndsCom): its values are not to be used"
                ))
            } else {
                value(member, values)
            };
            let r = match (r, simulated) {
                (Reading::Good(v), true) => {
                    Reading::Uncertain(v, "sent by a test (simulated) stream".into())
                }
                (r, _) => r,
            };
            out.push((i, r));
        }
    }

    fn dark(&self, s: usize, why: &str, out: &mut Vec<(usize, Reading)>) {
        for &i in &self.streams[s].2 {
            out.push((i, Reading::Bad(why.to_string())));
        }
    }

    /// Take what the listener heard; `Err` when it has stopped.
    fn take(&mut self, heard: Heard, out: &mut Vec<(usize, Reading)>) -> Result<(), DriverError> {
        match heard {
            Heard::State {
                stream,
                values,
                simulated,
                commissioning,
            } => {
                self.heard[stream] = true;
                self.state(stream, &values, simulated, commissioning, out);
            }
            Heard::Dark { stream, why } => {
                self.heard[stream] = true;
                self.dark(stream, &why, out);
            }
            Heard::Ended(why) => return Err(DriverError::Link(why)),
        }
        Ok(())
    }

    /// The points of streams not heard since connecting, bad.
    fn unheard(&self, out: &mut Vec<(usize, Reading)>) {
        let waited = self.settings.wait.as_secs_f64();
        for (s, (gocb, _, _)) in self.streams.iter().enumerate() {
            if !self.heard[s] {
                let why = format!(
                    "no GOOSE heard from {gocb} in {waited} s: check the interface, the VLAN \
                     and the control block's name, and that its publisher is enabled"
                );
                self.dark(s, &why, out);
            }
        }
    }
}

/// A member's reading from its stream's values.
fn value(member: &Member, values: &[Mms]) -> Reading {
    let at = |path: &[usize]| {
        let (first, rest) = path.split_first()?;
        pick(values.get(*first)?, rest)
    };
    let Some(found) = at(&member.path) else {
        return Reading::Bad(format!(
            "{} has no member {:?}: its data set sends {} members",
            member.gocb,
            member.path,
            values.len()
        ));
    };
    let v = match from_mms(found, None) {
        Ok(v) => v,
        Err(why) => return Reading::Bad(why),
    };
    reading(v, member.quality.as_deref().and_then(at).and_then(quality))
}

#[async_trait]
impl Driver for GooseDriver {
    fn describe(&self) -> String {
        match (&self.settings.capture, &self.settings.interface) {
            (Some(capture), _) => format!("iec61850-goose capture {}", capture.display()),
            (None, Some(iface)) => format!("iec61850-goose {iface}"),
            (None, None) => "iec61850-goose".into(),
        }
    }

    async fn connect(&mut self) -> Result<(), DriverError> {
        let wanted = self
            .streams
            .iter()
            .map(|(gocb, key, _)| Wanted {
                gocb: gocb.clone(),
                key: key.clone(),
                conf_rev: self.settings.stream(gocb).and_then(|s| s.conf_rev),
            })
            .collect();
        let listening = link::start(&self.settings, wanted)
            .await
            .map_err(DriverError::Link)?;
        self.listening = Some(listening);
        self.heard.fill(false);
        self.wait_until = Some(tokio::time::Instant::now() + self.settings.wait);
        Ok(())
    }

    async fn disconnect(&mut self) {
        // The thread sees the channel close and stops.
        self.listening = None;
    }

    fn pushes(&self) -> bool {
        true
    }

    async fn poll(&mut self, _: usize, _: &mut Vec<(usize, Reading)>) -> Result<(), DriverError> {
        Ok(())
    }

    async fn changes(&mut self, out: &mut Vec<(usize, Reading)>) -> Result<(), DriverError> {
        let waiting = self.wait_until.filter(|_| self.heard.contains(&false));
        let listening = self
            .listening
            .as_mut()
            .ok_or_else(|| DriverError::Link("not listening".into()))?;
        let first = tokio::select! {
            heard = listening.heard.recv() => heard,
            _ = tokio::time::sleep_until(waiting.unwrap_or_else(tokio::time::Instant::now)), if waiting.is_some() => {
                self.wait_until = None;
                self.unheard(out);
                return Ok(());
            }
        };
        let Some(first) = first else {
            return Err(DriverError::Link("the GOOSE listener stopped".into()));
        };
        let mut all = vec![first];
        while all.len() < 256 {
            match listening.heard.try_recv() {
                Ok(more) => all.push(more),
                Err(_) => break,
            }
        }
        if let Ok(c) = listening.counted.lock() {
            self.counted = *c;
        }
        for heard in all {
            self.take(heard, out)?;
        }
        Ok(())
    }

    fn counters(&self) -> Vec<(&'static str, Value)> {
        let c = self
            .listening
            .as_ref()
            .and_then(|l| l.counted.lock().ok().map(|c| *c))
            .unwrap_or(self.counted);
        let n = |v: u64| Value::Int(i64::try_from(v).unwrap_or(i64::MAX));
        vec![
            ("frames", n(c.frames)),
            ("changes", n(c.changes)),
            ("missed", n(c.missed)),
            ("replays", n(c.replays)),
            ("expiries", n(c.expiries)),
            ("refused", n(c.refused)),
            ("malformed", n(c.malformed)),
            ("dropped", n(c.dropped)),
        ]
    }

    async fn write(&mut self, _: usize, _: &Value) -> Result<(), DriverError> {
        Err(DriverError::Device(
            "GOOSE is listened to here, never sent".into(),
        ))
    }
}

/// How GOOSE points are named and checked.
pub struct GooseSources;

impl Sources for GooseSources {
    fn resolve(
        &self,
        point: &PointConfig,
        kind: Option<Kind>,
        access: Access,
    ) -> Result<Option<Kind>, String> {
        Member::parse(&point.source)?;
        if point.order.is_some() {
            return Err("a GOOSE value says its own encoding: give no order".into());
        }
        if let Some(kind @ (Kind::Bcd16 | Kind::Bcd32)) = kind {
            return Err(format!("{} is for register devices", kind.name()));
        }
        if access.writable() {
            return Err(
                "GOOSE points are read only: the gateway listens, and never publishes GOOSE".into(),
            );
        }
        Ok(kind)
    }
}

#[cfg(test)]
mod tests;
