//! What srad hands a node's or device's store (births, data, going
//! stale), decoded and sent on to the gateway.

use clasp_core::Value;
use srad_app::generic_app::{MetricStore, StateUpdateError};
use srad_app::{MetricBirthDetails, MetricDetails};
use srad_types::constants::BDSEQ;
use srad_types::payload::{self, property_value, DataType};
use srad_types::MetricId;
use std::collections::HashMap;
use tokio::sync::mpsc::UnboundedSender;

use super::value::to_clasp;

/// A node, or a device on one.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Who {
    pub group: String,
    pub node: String,
    pub device: Option<String>,
}

/// A metric's value now: `Ok(None)` for a null, `Err` when it does not
/// decode. `quality` says why it is not good, when its Quality property
/// says so.
#[derive(Clone, Debug)]
pub struct Reading {
    pub name: String,
    pub value: Result<Option<Value>, String>,
    pub quality: Option<String>,
}

/// A metric as its BIRTH gives it.
#[derive(Clone, Debug)]
pub struct Born {
    pub reading: Reading,
    pub alias: Option<u64>,
    pub datatype: DataType,
    pub unit: Option<String>,
    pub range: Option<(f64, f64)>,
    pub description: Option<String>,
    pub read_only: bool,
}

#[derive(Debug)]
pub enum Happening {
    Birth(Who, Vec<Born>),
    Data(Who, Vec<Reading>),
    Stale(Who),
}

/// One node's or device's store.
pub struct Store {
    who: Who,
    tell: UnboundedSender<Happening>,
    known: HashMap<MetricId, (String, DataType)>,
}

impl Store {
    pub fn new(who: Who, tell: UnboundedSender<Happening>) -> Store {
        Store {
            who,
            tell,
            known: HashMap::new(),
        }
    }
}

impl MetricStore for Store {
    fn set_stale(&mut self) {
        let _ = self.tell.send(Happening::Stale(self.who.clone()));
    }

    fn update_from_birth(
        &mut self,
        details: Vec<(MetricBirthDetails, MetricDetails)>,
    ) -> Result<(), StateUpdateError> {
        self.known.clear();
        let mut born = Vec::with_capacity(details.len());
        for (birth, detail) in details {
            if birth.name == BDSEQ {
                continue;
            }
            self.known.insert(
                MetricId::Name(birth.name.clone()),
                (birth.name.clone(), birth.datatype),
            );
            if let Some(alias) = birth.alias {
                self.known
                    .insert(MetricId::Alias(alias), (birth.name.clone(), birth.datatype));
            }
            let props = Props::of(detail.properties);
            let value = if detail.is_historical {
                Ok(None)
            } else {
                to_clasp(birth.datatype, detail.value)
            };
            born.push(Born {
                reading: Reading {
                    name: birth.name,
                    value,
                    quality: props.quality(),
                },
                alias: birth.alias,
                datatype: birth.datatype,
                unit: props.text(&["engUnit", "EngUnit", "engineeringUnits", "unit", "units"]),
                range: props.number("engLow").zip(props.number("engHigh")),
                description: props.text(&[
                    "Documentation",
                    "documentation",
                    "Tooltip",
                    "tooltip",
                    "description",
                ]),
                read_only: props.flag("readOnly"),
            });
        }
        let _ = self.tell.send(Happening::Birth(self.who.clone(), born));
        Ok(())
    }

    fn update_from_data(
        &mut self,
        details: Vec<(MetricId, MetricDetails)>,
    ) -> Result<(), StateUpdateError> {
        let mut readings = Vec::with_capacity(details.len());
        for (id, detail) in details {
            let Some((name, datatype)) = self.known.get(&id) else {
                return Err(StateUpdateError::UnknownMetric);
            };
            // A stored value from before; the gateway shows what is now.
            if detail.is_historical {
                continue;
            }
            readings.push(Reading {
                name: name.clone(),
                value: to_clasp(*datatype, detail.value),
                quality: Props::of(detail.properties).quality(),
            });
        }
        if !readings.is_empty() {
            let _ = self.tell.send(Happening::Data(self.who.clone(), readings));
        }
        Ok(())
    }
}

/// A metric's properties, read through the payload's own form (srad's
/// property set has no getters).
struct Props(HashMap<String, property_value::Value>);

impl Props {
    fn of(set: Option<srad_types::PropertySet>) -> Props {
        let Some(set) = set else {
            return Props(HashMap::new());
        };
        let set = payload::PropertySet::from(set);
        Props(
            set.keys
                .into_iter()
                .zip(set.values)
                .filter_map(|(k, v)| Some((k, v.value?)))
                .collect(),
        )
    }

    fn text(&self, keys: &[&str]) -> Option<String> {
        keys.iter().find_map(|k| match self.0.get(*k) {
            Some(property_value::Value::StringValue(s)) if !s.trim().is_empty() => {
                Some(s.trim().to_string())
            }
            _ => None,
        })
    }

    fn number(&self, key: &str) -> Option<f64> {
        match self.0.get(key)? {
            property_value::Value::FloatValue(n) => Some((*n).into()),
            property_value::Value::DoubleValue(n) => Some(*n),
            property_value::Value::IntValue(n) => Some((*n as i32).into()),
            property_value::Value::LongValue(n) => Some(*n as i64 as f64),
            _ => None,
        }
    }

    fn flag(&self, key: &str) -> bool {
        matches!(
            self.0.get(key),
            Some(property_value::Value::BooleanValue(true))
        )
    }

    fn quality(&self) -> Option<String> {
        let code = match self.0.get("Quality")? {
            property_value::Value::IntValue(n) => *n as i32,
            property_value::Value::LongValue(n) => *n as i32,
            _ => return None,
        };
        quality_word(code)
    }
}

/// Why a metric's Quality property says it is not good, or `None` when it
/// is. Producers differ: the older Sparkplug examples use 192 for good and
/// 500 for stale; Ignition 8 uses its quality codes, whose top two bits say
/// good (00), uncertain (01) or bad (1x), and 0 is good (unspecified).
pub fn quality_word(code: i32) -> Option<String> {
    if code == 500 {
        return Some("stale".into());
    }
    let level = (code as u32) >> 30;
    let sub = (code as u32) & 0xFFFF;
    match level {
        0 => None,
        1 => Some(format!("uncertain ({sub})")),
        _ if sub == 516 => Some("stale".into()),
        _ => Some(format!("bad ({sub})")),
    }
}

#[cfg(test)]
mod tests {
    use super::{payload, property_value, quality_word, Props};

    #[test]
    fn units_ranges_and_read_only_come_from_the_properties() {
        let value = |v| payload::PropertyValue {
            r#type: None,
            is_null: None,
            value: Some(v),
        };
        let set = payload::PropertySet {
            keys: vec![
                "engUnit".into(),
                "engLow".into(),
                "engHigh".into(),
                "readOnly".into(),
                "Quality".into(),
            ],
            values: vec![
                value(property_value::Value::StringValue("°C".into())),
                value(property_value::Value::DoubleValue(-20.0)),
                value(property_value::Value::FloatValue(120.0)),
                value(property_value::Value::BooleanValue(true)),
                value(property_value::Value::IntValue(500)),
            ],
        };
        let props = Props::of(Some(srad_types::PropertySet::try_from(set).unwrap()));
        assert_eq!(props.text(&["engUnit"]).as_deref(), Some("°C"));
        assert_eq!(
            props.number("engLow").zip(props.number("engHigh")),
            Some((-20.0, 120.0))
        );
        assert!(props.flag("readOnly"));
        assert_eq!(props.quality().as_deref(), Some("stale"));
        assert_eq!(Props::of(None).quality(), None);
    }

    #[test]
    fn qualities_are_read_as_either_kind_of_producer_writes_them() {
        assert_eq!(quality_word(192), None);
        assert_eq!(quality_word(0), None);
        assert_eq!(quality_word(500).as_deref(), Some("stale"));
        assert_eq!(quality_word(-2147483132).as_deref(), Some("stale"));
        assert_eq!(quality_word(-2147483136).as_deref(), Some("bad (512)"));
        assert_eq!(
            quality_word(0x4000_0000 | 1024).as_deref(),
            Some("uncertain (1024)")
        );
    }
}
