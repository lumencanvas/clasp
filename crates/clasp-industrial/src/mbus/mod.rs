//! Wired M-Bus meters (EN 13757-2/-3): heat, water, gas and electricity
//! meters read through a level converter on a serial port, or an M-Bus
//! gateway on TCP, on the `mbus-kit` crate.
//!
//! The gateway is the bus's master. Each poll reads every meter its points
//! name, one after another: a link reset, then `REQ_UD2` until the meter
//! has sent all its telegrams (by primary address, or selected by the
//! identification number printed on it), and every point of that meter
//! takes its record from the readout. A point names its meter and record,
//! `5 energy` or `12345678 volume storage 1` (see [`source`]).
//!
//! Quantities are published in one unit each, whatever the meter counts
//! in: energy in kWh, volume in m³, power in kW, volume flow in m³/h,
//! temperatures in °C, so meters from different makers read alike; a point
//! that names another unit of the quantity (MWh, GJ, l, l/h) gets that.
//! A meter whose status byte reports an error has its values published
//! uncertain, with the reason; a record the meter flags, or a BCD error
//! code, is bad. Meters are polled every 60 s unless `interval_ms` says
//! otherwise. M-Bus is read only here: a point cannot be written.

mod browse;
mod link;
mod records;
mod settings;
pub mod source;
mod units;

#[cfg(test)]
mod search_tests;
#[cfg(test)]
mod tests;

use async_trait::async_trait;
use clasp_core::Value;
use mbus_kit::master::Outcome;

use crate::config::Device;
use crate::datatype::Kind;
use crate::driver::{Driver, DriverError, Reading, Sources};
use crate::point::{Access, PointConfig};
pub use browse::browse;
use link::{Bus, ReadOut};
use records::{Rec, Telegrams, Val};
pub use settings::{Interface, Settings, DEFAULT_INTERVAL_MS, OPTIONS};
pub use source::{Meter, Source, What};
pub use units::Dim;

/// A point as the driver reads it.
#[derive(Clone, Debug)]
struct Planned {
    source: Source,
    kind: Option<Kind>,
    /// The unit it is published in.
    unit: Option<String>,
}

/// A gateway's link to one bus.
pub struct MbusDriver {
    settings: Settings,
    points: Vec<Planned>,
    /// For each poll group, the meters read and their points.
    groups: Vec<Vec<(Meter, Vec<usize>)>>,
    bus: Option<Bus>,
}

impl MbusDriver {
    pub fn new(settings: Settings, device: &Device) -> Result<MbusDriver, String> {
        let mut points = Vec::new();
        let mut groups: Vec<Vec<(Meter, Vec<usize>)>> = vec![Vec::new(); device.groups.len()];
        for (index, point) in device.points.iter().enumerate() {
            let source = Source::parse(&point.source)?;
            if point.access.readable() {
                let meters = groups
                    .get_mut(point.group)
                    .ok_or_else(|| format!("{}: no such poll group", point.name))?;
                match meters.iter_mut().find(|(m, _)| *m == source.meter) {
                    Some((_, indexes)) => indexes.push(index),
                    None => meters.push((source.meter, vec![index])),
                }
            }
            points.push(Planned {
                source,
                kind: point.kind,
                unit: point.unit.clone(),
            });
        }
        Ok(MbusDriver {
            settings,
            points,
            groups,
            bus: None,
        })
    }

    /// The readings of a meter's points from one readout of it.
    fn readings(&self, meter: Meter, read: &ReadOut, indexes: &[usize]) -> Vec<(usize, Reading)> {
        let silent = match read.outcome {
            Outcome::NoReply { heard } => {
                Some(format!("meter {meter} does not answer: heard {heard}"))
            }
            Outcome::WrongMeter(_) => Some(format!("meter {meter}: {}", read.outcome)),
            _ if read.frames.is_empty() => Some(format!("meter {meter}: {}", read.outcome)),
            _ => None,
        };
        if let Some(why) = silent {
            return indexes
                .iter()
                .map(|&i| (i, Reading::Bad(why.clone())))
                .collect();
        }
        let telegrams = Telegrams::from_frames(&read.frames);
        indexes
            .iter()
            .map(|&i| (i, self.reading(&self.points[i], &telegrams, &read.outcome)))
            .collect()
    }

    fn reading(&self, point: &Planned, telegrams: &Telegrams, outcome: &Outcome) -> Reading {
        let meter = point.source.meter;
        let rec = match &point.source.what {
            What::Status => {
                return telegrams.status_value().map_or_else(
                    || Reading::Bad(format!("meter {meter} sent no status")),
                    Reading::Good,
                )
            }
            What::Meter => {
                return telegrams.meter_value().map_or_else(
                    || Reading::Bad(format!("meter {meter} did not say who it is")),
                    Reading::Good,
                )
            }
            what => telegrams.find(what),
        };
        let Some(rec) = rec else {
            return Reading::Bad(missing(point, telegrams, outcome));
        };
        match value(point, rec) {
            Ok(v) => match telegrams.trouble() {
                Some(why) => Reading::Uncertain(v, why.into()),
                None => Reading::Good(v),
            },
            Err(why) => Reading::Bad(why),
        }
    }

    fn bus(&mut self) -> Result<&mut Bus, DriverError> {
        self.bus
            .as_mut()
            .ok_or_else(|| DriverError::Link("not connected to the bus".into()))
    }
}

/// Why a point's record is not in the readout.
fn missing(point: &Planned, telegrams: &Telegrams, outcome: &Outcome) -> String {
    let meter = point.source.meter;
    let named = match &point.source.what {
        What::Index(n) => format!("record {n} (it sent {})", telegrams.records.len()),
        What::Record(key) => format!("{key} record"),
        _ => "such record".into(),
    };
    match (&telegrams.cut, outcome) {
        (Some(cut), _) => format!("meter {meter} sent no {named} before this: {cut}"),
        (None, Outcome::Complete) => format!("meter {meter} sends no {named}"),
        (None, other) => format!("meter {meter} sent no {named}: {other}"),
    }
}

/// A record's value as the point publishes it: in its unit, of its type.
fn value(point: &Planned, rec: &Rec) -> Result<Value, String> {
    match &rec.value {
        Val::Invalid(why) => Err(why.clone()),
        Val::Empty => Err("the record carries no value".into()),
        Val::Text(text) => match point.kind {
            None | Some(Kind::String(_)) => Ok(Value::String(text.clone())),
            Some(k) => Err(format!("the record is {text:?}, not a {}", k.name())),
        },
        Val::Number { value, unit, whole } => {
            let (number, converted) = in_unit(point, rec, *value, unit.as_deref())?;
            Ok(match point.kind {
                Some(Kind::Bool) => Value::Bool(number != 0.0),
                Some(Kind::String(_)) => Value::String(number.to_string()),
                Some(k) if k.is_numeric() && !matches!(k, Kind::Float32 | Kind::Float64) => {
                    Value::Int(number.round() as i64)
                }
                None if *whole && !converted && number.abs() < 9.0e15 => Value::Int(number as i64),
                _ => Value::Float(number),
            })
        }
    }
}

/// A number in the point's unit, and whether it was converted.
fn in_unit(
    point: &Planned,
    rec: &Rec,
    value: f64,
    from: Option<&str>,
) -> Result<(f64, bool), String> {
    let dim = point.source.dim().or_else(|| {
        // A record named by its place: its quantity's, else its unit's.
        source::quantity(&rec.key)
            .and_then(|(_, d)| d)
            .or_else(|| from.and_then(units::dim_of))
    });
    let to = match (point.unit.as_deref(), point.source.dim()) {
        (Some(unit), _) => unit,
        (None, Some(d)) => d.unit(),
        (None, None) => return Ok((value, false)),
    };
    let Some(dim) = dim else {
        return Ok((value, false));
    };
    if !dim.knows(to) {
        if point.source.dim().is_some() {
            return Err(format!("{to} is not a unit of {}", dim.name()));
        }
        // A unit of no quantity the gateway knows is only a label.
        if units::dim_of(to).is_none() {
            return Ok((value, false));
        }
        return Err(format!(
            "the record is {}, which is not in {to}",
            rec.quantity
        ));
    }
    let Some(from) = from else {
        return Err(format!(
            "the meter gives its {} without a unit",
            rec.quantity
        ));
    };
    dim.convert(value, from, to)
        .map(|v| (v, true))
        .ok_or_else(|| {
            format!(
                "the meter gives its {} in {from}, which the gateway does not turn into {to}",
                rec.quantity
            )
        })
}

#[async_trait]
impl Driver for MbusDriver {
    fn describe(&self) -> String {
        self.settings.describe()
    }

    async fn connect(&mut self) -> Result<(), DriverError> {
        self.bus = Some(Bus::open(&self.settings).await.map_err(DriverError::Link)?);
        Ok(())
    }

    async fn disconnect(&mut self) {
        self.bus = None;
    }

    async fn poll(
        &mut self,
        group: usize,
        out: &mut Vec<(usize, Reading)>,
    ) -> Result<(), DriverError> {
        let Some(meters) = self.groups.get(group).cloned() else {
            return Ok(());
        };
        for (meter, indexes) in meters {
            let read = self
                .bus()?
                .readout(meter.target())
                .await
                .map_err(DriverError::Link)?;
            out.extend(self.readings(meter, &read, &indexes));
        }
        Ok(())
    }

    async fn write(&mut self, _index: usize, _raw: &Value) -> Result<(), DriverError> {
        Err(DriverError::Device(
            "M-Bus meters are read only here".into(),
        ))
    }
}

/// Checks M-Bus points when the device is built.
pub struct MbusSources;

impl Sources for MbusSources {
    fn resolve(
        &self,
        point: &PointConfig,
        kind: Option<Kind>,
        access: Access,
    ) -> Result<Option<Kind>, String> {
        if access.writable() {
            return Err("M-Bus meters are read only here: a point cannot be written".into());
        }
        if point.order.is_some() {
            return Err("an M-Bus record says how its bytes go: it takes no order".into());
        }
        let source = Source::parse(&point.source)?;
        if matches!(source.what, What::Status | What::Meter) {
            if kind.is_some() {
                return Err(format!(
                    "{source} is a map of what the meter says: it takes no type"
                ));
            }
            return Ok(None);
        }
        if matches!(kind, Some(Kind::Bcd16 | Kind::Bcd32)) {
            return Err(
                "the meter's coding says how a record is sent: give no type, or a number type"
                    .into(),
            );
        }
        if let (Some(dim), Some(unit)) = (source.dim(), point.unit.as_deref()) {
            if !dim.knows(unit) {
                return Err(format!(
                    "unit {unit:?} is not a unit of {}: give one of {}",
                    dim.name(),
                    dim.symbols()
                ));
            }
        }
        Ok(kind.or(source.dim().map(|_| Kind::Float64)))
    }
}

/// The unit a point is published in when it names none: its quantity's.
pub fn unit_of(source: &str) -> Option<String> {
    Source::parse(source)
        .ok()?
        .dim()
        .map(|d| d.unit().to_string())
}

/// The options with the M-Bus poll interval, 60 s, when they give none.
pub fn with_defaults(options: &serde_json::Value) -> serde_json::Value {
    let mut options = options.clone();
    match &mut options {
        serde_json::Value::Object(map) => {
            map.entry("interval_ms")
                .or_insert(serde_json::json!(DEFAULT_INTERVAL_MS));
        }
        serde_json::Value::Null => {
            options = serde_json::json!({ "interval_ms": DEFAULT_INTERVAL_MS });
        }
        _ => {}
    }
    options
}
