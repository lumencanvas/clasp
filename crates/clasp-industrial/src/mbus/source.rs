//! A point's source: which meter, and which of its records.
//!
//! `5 energy` is the energy record of the meter at primary address 5;
//! `12345678 volume storage 1` the volume of storage 1 (last billing
//! date, on most meters) of the meter whose identification number,
//! printed on it, is 12345678. Eight digits are always a secondary
//! address; 1 to 250, or 254 on a bus with one meter, a primary one.
//!
//! What follows the meter is the record's quantity, as mbus-kit names it
//! (`energy`, `volume flow`, `flow temperature`, words joined by spaces or
//! `_`), then what tells two records of it apart, as the meter sends them:
//! modifiers (`backward`, `average`), `maximum` or `minimum` (`max`,
//! `min`), `during error`, then `storage N`, `tariff N`, `subunit N`. Or
//! `record N`, the Nth record the meter sends (from 0, as libmbus counts),
//! for one that the words do not single out; `status`, the meter's status
//! byte; `meter`, who it is.

use mbus_kit::master::{SecondaryAddress, Target};
use std::fmt;

use super::units::Dim;

/// A meter on the bus.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Meter {
    Primary(u8),
    /// The identification number printed on the meter.
    Secondary(u32),
}

impl Meter {
    pub fn parse(text: &str) -> Result<Meter, String> {
        let text = text.trim();
        if text.len() == 8 && text.bytes().all(|b| b.is_ascii_digit()) {
            return Ok(Meter::Secondary(text.parse().unwrap_or(0)));
        }
        match text.parse::<u16>() {
            Ok(a @ (1..=250 | 254)) => Ok(Meter::Primary(a as u8)),
            Ok(0) => Err(
                "primary address 0 is where an unset meter answers: give it an address of its own, or use its 8-digit identification number"
                    .into(),
            ),
            _ => Err(format!(
                "{text:?} is not a meter: a primary address from 1 to 250 (254 on a bus with one meter), or the 8-digit identification number printed on it"
            )),
        }
    }

    pub fn target(&self) -> Target {
        match *self {
            Meter::Primary(a) => Target::Primary(a),
            Meter::Secondary(id) => {
                Target::Secondary(SecondaryAddress::id(id).unwrap_or(SecondaryAddress::ANY))
            }
        }
    }
}

impl fmt::Display for Meter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Meter::Primary(a) => write!(f, "{a}"),
            Meter::Secondary(id) => write!(f, "{id:08}"),
        }
    }
}

/// Which of a meter's records.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum What {
    /// The status byte of the meter's header.
    Status,
    /// Who the meter is: identification number, manufacturer, medium.
    Meter,
    /// The Nth record, from 0.
    Index(usize),
    /// A record by its words, normalized as `records::key` makes them.
    Record(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    pub meter: Meter,
    pub what: What,
}

impl Source {
    pub fn parse(text: &str) -> Result<Source, String> {
        let text = text.trim();
        let (meter, rest) = text.split_once(char::is_whitespace).ok_or_else(|| {
            format!(
                "{text:?}: give the meter, then the record, such as 5 energy or 12345678 volume"
            )
        })?;
        let meter = Meter::parse(meter)?;
        let words = normalize(rest);
        let what = match words.as_str() {
            "status" => What::Status,
            "meter" => What::Meter,
            _ => match words.strip_prefix("record ") {
                Some(n) => What::Index(n.parse().map_err(|_| {
                    format!("record {n:?}: give the record's place, from 0, such as record 3")
                })?),
                None => {
                    let key = aliased(&words);
                    if quantity(&key).is_none() {
                        return Err(format!(
                            "{rest:?} is not an M-Bus record: start with its quantity, such as energy, volume, power, volume flow, flow temperature or return temperature; or give record N, status or meter"
                        ));
                    }
                    What::Record(key)
                }
            },
        };
        Ok(Source { meter, what })
    }

    /// The dimension of what the source names, when it is a quantity the
    /// gateway converts.
    pub fn dim(&self) -> Option<Dim> {
        match &self.what {
            What::Record(key) => quantity(key).and_then(|(_, dim)| dim),
            _ => None,
        }
    }
}

impl fmt::Display for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.what {
            What::Status => write!(f, "{} status", self.meter),
            What::Meter => write!(f, "{} meter", self.meter),
            What::Index(n) => write!(f, "{} record {n}", self.meter),
            What::Record(key) => write!(f, "{} {key}", self.meter),
        }
    }
}

/// Lower case words joined by single spaces: `_`, `-` and anything else
/// that is not a letter or digit separates words.
pub fn normalize(text: &str) -> String {
    let mut out = String::new();
    for word in text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
    {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(&word.to_lowercase());
    }
    out
}

/// The words of a key with the short forms written out.
fn aliased(words: &str) -> String {
    // A quantity named in full, longer than a short form it starts with
    // (flow temperature, time point), keeps its name.
    let named = quantity(words).map_or(0, |(name, _)| normalize(name).split(' ').count());
    let words: Vec<&str> = words.split(' ').collect();
    let mut out: Vec<&str> = Vec::new();
    let mut i = 0;
    // The quantity first, by its short names.
    let lead: &[(&[&str], &str)] = &[
        (&["flow"], "volume flow"),
        (&["datetime"], "date and time"),
        (&["date", "time"], "date and time"),
        (&["time"], "date and time"),
        (&["hca"], "heat cost allocation"),
    ];
    for (short, long) in lead {
        if words.len() >= short.len() && words[..short.len()] == **short && named < short.len() {
            out.push(long);
            i = short.len();
            break;
        }
    }
    for word in &words[i..] {
        out.push(match *word {
            "max" => "maximum",
            "min" => "minimum",
            w => w,
        });
    }
    out.join(" ")
}

/// The quantity a key starts with, and its dimension when the gateway
/// converts it: the longest name of mbus-kit's that the key starts with.
pub fn quantity(key: &str) -> Option<(&'static str, Option<Dim>)> {
    QUANTITIES
        .iter()
        .filter(|(name, _)| {
            let name = normalize(name);
            key == name || key.starts_with(&format!("{name} "))
        })
        .max_by_key(|(name, _)| name.len())
        .map(|(name, dim)| (*name, *dim))
}

/// The names of mbus-kit 0.5's quantities (`Kind::name`), and the
/// dimension of those the gateway converts to one unit.
const QUANTITIES: &[(&str, Option<Dim>)] = &[
    ("energy", Some(Dim::Energy)),
    ("volume", Some(Dim::Volume)),
    ("mass", Some(Dim::Mass)),
    ("on time", Some(Dim::Hours)),
    ("operating time", Some(Dim::Hours)),
    ("power", Some(Dim::Power)),
    ("volume flow", Some(Dim::VolumeFlow)),
    ("mass flow", Some(Dim::MassFlow)),
    ("flow temperature", Some(Dim::Temperature)),
    ("return temperature", Some(Dim::Temperature)),
    ("temperature difference", Some(Dim::TemperatureDifference)),
    ("external temperature", Some(Dim::Temperature)),
    ("pressure", Some(Dim::Pressure)),
    ("date", None),
    ("date and time", None),
    ("heat cost allocation", None),
    ("averaging duration", Some(Dim::Seconds)),
    ("actuality duration", Some(Dim::Seconds)),
    ("fabrication number", None),
    ("identification", None),
    ("bus address", None),
    ("plain-text unit", None),
    ("manufacturer specific", None),
    ("credit", None),
    ("debit", None),
    ("access number", None),
    ("medium", None),
    ("manufacturer", None),
    ("parameter set", None),
    ("model version", None),
    ("hardware version", None),
    ("firmware version", None),
    ("software version", None),
    ("customer location", None),
    ("customer", None),
    ("error flags", None),
    ("error mask", None),
    ("digital output", None),
    ("digital input", None),
    ("baud rate", None),
    ("response delay", None),
    ("retry", None),
    ("remote control", None),
    ("first storage number", None),
    ("last storage number", None),
    ("storage block size", None),
    ("storage interval", Some(Dim::Seconds)),
    ("operator specific", None),
    ("time point (second)", None),
    ("duration since last readout", Some(Dim::Seconds)),
    ("tariff start", None),
    ("tariff duration", Some(Dim::Seconds)),
    ("tariff period", Some(Dim::Seconds)),
    ("dimensionless", None),
    ("transmission period", Some(Dim::Seconds)),
    ("voltage", Some(Dim::Voltage)),
    ("current", Some(Dim::Current)),
    ("reset counter", None),
    ("cumulation counter", None),
    ("control signal", None),
    ("day of week", None),
    ("week number", None),
    ("day change", None),
    ("parameter activation", None),
    ("supplier information", None),
    ("duration since last cumulation", Some(Dim::Seconds)),
    ("battery operating time", Some(Dim::Hours)),
    ("battery change", None),
    ("signal level", None),
    ("daylight saving", None),
    ("listening window", None),
    ("remaining battery life", None),
    ("stop count", None),
    ("reactive energy", Some(Dim::ReactiveEnergy)),
    ("apparent energy", Some(Dim::ApparentEnergy)),
    ("reactive power", Some(Dim::ReactivePower)),
    ("apparent power", Some(Dim::ApparentPower)),
    ("relative humidity", Some(Dim::Percent)),
    ("phase U-U", None),
    ("phase U-I", None),
    ("frequency", Some(Dim::Frequency)),
    ("temperature limit", Some(Dim::Temperature)),
    ("cumulative max power", Some(Dim::Power)),
    ("selected application", None),
    ("sub-device types", None),
    ("carbon dioxide", None),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meters_and_records() {
        let s = Source::parse("5 energy").unwrap();
        assert_eq!(s.meter, Meter::Primary(5));
        assert_eq!(s.what, What::Record("energy".into()));
        assert_eq!(s.dim(), Some(Dim::Energy));
        let s = Source::parse("12345678  Flow_Temperature").unwrap();
        assert_eq!(s.meter, Meter::Secondary(12_345_678));
        assert_eq!(s.what, What::Record("flow temperature".into()));
        assert_eq!(s.to_string(), "12345678 flow temperature");
        assert_eq!(
            Source::parse("00000042 volume flow max storage 5").unwrap(),
            Source {
                meter: Meter::Secondary(42),
                what: What::Record("volume flow maximum storage 5".into()),
            }
        );
        assert_eq!(
            Source::parse("3 flow").unwrap().what,
            What::Record("volume flow".into())
        );
        assert_eq!(
            Source::parse("3 flow temperature").unwrap().dim(),
            Some(Dim::Temperature)
        );
        assert_eq!(
            Source::parse("3 date_time").unwrap().what,
            What::Record("date and time".into())
        );
        assert_eq!(Source::parse("254 status").unwrap().what, What::Status);
        assert_eq!(Source::parse("7 meter").unwrap().what, What::Meter);
        assert_eq!(Source::parse("7 record 12").unwrap().what, What::Index(12));
        assert_eq!(
            Source::parse("7 reactive energy").unwrap().dim(),
            Some(Dim::ReactiveEnergy)
        );
    }

    #[test]
    fn what_is_not_a_source() {
        for (text, says) in [
            ("energy", "give the meter"),
            ("0 energy", "unset meter"),
            ("251 energy", "1 to 250"),
            ("1234567 energy", "1 to 250"),
            ("5 enrgy", "not an M-Bus record"),
            ("5 record x", "record N"),
        ] {
            let e = Source::parse(text).unwrap_err();
            assert!(e.contains(says) || e.contains("record 3"), "{text}: {e}");
        }
    }
}
