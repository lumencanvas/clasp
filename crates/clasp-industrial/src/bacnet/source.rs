//! A BACnet point's source: an object and one of its properties, as
//! building automation tools write them.
//!
//! `AV3`, `av:3`, `analog-value:3`, `analogValue,3` and `ANALOG_VALUE 3`
//! all name Analog Value 3. A property follows a dot, by name in any of
//! those styles or by number (`AI1.units`, `AV3.85`); with none it is
//! the present value. An array element follows in brackets
//! (`MV2.state-text[1]`).

use std::fmt;

use bacnet_types::enums::{ObjectType, PropertyIdentifier};
use bacnet_types::primitives::ObjectIdentifier;

use crate::datatype::Kind;

/// The short names building tools use, beside each type's full name.
const SHORT: &[(&str, ObjectType)] = &[
    ("ai", ObjectType::ANALOG_INPUT),
    ("ao", ObjectType::ANALOG_OUTPUT),
    ("av", ObjectType::ANALOG_VALUE),
    ("bi", ObjectType::BINARY_INPUT),
    ("bo", ObjectType::BINARY_OUTPUT),
    ("bv", ObjectType::BINARY_VALUE),
    ("mi", ObjectType::MULTI_STATE_INPUT),
    ("mo", ObjectType::MULTI_STATE_OUTPUT),
    ("mv", ObjectType::MULTI_STATE_VALUE),
    ("msi", ObjectType::MULTI_STATE_INPUT),
    ("mso", ObjectType::MULTI_STATE_OUTPUT),
    ("msv", ObjectType::MULTI_STATE_VALUE),
    ("dev", ObjectType::DEVICE),
];

/// The largest instance number an object can have.
pub const MAX_INSTANCE: u32 = 4_194_302;

/// An object's property, and an element of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Source {
    pub object: ObjectIdentifier,
    pub property: PropertyIdentifier,
    pub index: Option<u32>,
}

impl Source {
    /// Read `text` as a source, saying what is wrong with it.
    pub fn parse(text: &str) -> Result<Source, String> {
        let text = text.trim();
        let bad = |why: &str| Err(format!("{text:?} is not a BACnet object: {why}"));
        if text.is_empty() {
            return bad("give one, as AV3 or analog-value:3");
        }
        let (text, index) = match text.strip_suffix(']').and_then(|t| t.rsplit_once('[')) {
            Some((before, n)) => match n.trim().parse::<u32>() {
                Ok(n) => (before, Some(n)),
                Err(_) => return bad("an array element is a number in brackets"),
            },
            None => (text, None),
        };
        let (object, property) = match text.split_once('.') {
            Some((object, property)) => (object, Some(property)),
            None => (text, None),
        };
        let object = object.trim();
        // The type is everything before the instance's digits.
        let digits = object.len()
            - object
                .chars()
                .rev()
                .take_while(char::is_ascii_digit)
                .count();
        let (name, instance) = object.split_at(digits);
        let name = name.trim_end_matches([':', ',', ' ', '_', '-']);
        if instance.is_empty() || name.is_empty() {
            return bad("give its type and instance, as AV3 or analog-value:3");
        }
        let Some(object_type) = object_type(name) else {
            return bad(&format!("{name:?} is not an object type"));
        };
        let instance = match instance.parse::<u32>() {
            Ok(n) if n <= MAX_INSTANCE => n,
            _ => return bad(&format!("an instance is 0 to {MAX_INSTANCE}")),
        };
        let property = match property.map(str::trim) {
            None => PropertyIdentifier::PRESENT_VALUE,
            Some(p) => match property_id(p) {
                Some(p) => p,
                None => return bad(&format!("{p:?} is not a property")),
            },
        };
        let object = ObjectIdentifier::new(object_type, instance).map_err(|e| e.to_string())?;
        Ok(Source {
            object,
            property,
            index,
        })
    }

    pub fn is_present_value(&self) -> bool {
        self.property == PropertyIdentifier::PRESENT_VALUE && self.index.is_none()
    }

    /// Whether its object's Status_Flags say how good it is: the present
    /// value of an analog, binary or multistate object. Polled or sent by
    /// COV, a point is judged the same way.
    pub fn flagged(&self) -> bool {
        self.is_present_value() && family(self.object.object_type()) != Family::Other
    }

    /// The kind its value has, where the object's type says it: a present
    /// value of an analog object is a float, of a binary one a bool, of a
    /// multi-state one a whole number.
    pub fn kind(&self) -> Option<Kind> {
        if !self.is_present_value() {
            return None;
        }
        match family(self.object.object_type()) {
            Family::Analog => Some(Kind::Float32),
            Family::Binary => Some(Kind::Bool),
            Family::MultiState => Some(Kind::Uint32),
            Family::Other => None,
        }
    }
}

impl fmt::Display for Source {
    /// Short names where tools have them (`AV3`), else the type's name
    /// (`schedule:1`); the property after a dot unless it is the present
    /// value.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let ty = self.object.object_type();
        match SHORT.iter().take(9).find(|(_, t)| *t == ty) {
            Some((short, _)) => write!(f, "{}", short.to_ascii_uppercase())?,
            None => write!(f, "{}:", name_of(ty.name(), ty.to_raw()))?,
        }
        write!(f, "{}", self.object.instance_number())?;
        if self.property != PropertyIdentifier::PRESENT_VALUE || self.index.is_some() {
            let p = self.property;
            write!(f, ".{}", name_of(p.name(), p.to_raw()))?;
        }
        if let Some(i) = self.index {
            write!(f, "[{i}]")?;
        }
        Ok(())
    }
}

/// How an object's present value behaves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    Analog,
    Binary,
    MultiState,
    Other,
}

pub fn family(ty: ObjectType) -> Family {
    match ty {
        ObjectType::ANALOG_INPUT | ObjectType::ANALOG_OUTPUT | ObjectType::ANALOG_VALUE => {
            Family::Analog
        }
        ObjectType::BINARY_INPUT | ObjectType::BINARY_OUTPUT | ObjectType::BINARY_VALUE => {
            Family::Binary
        }
        ObjectType::MULTI_STATE_INPUT
        | ObjectType::MULTI_STATE_OUTPUT
        | ObjectType::MULTI_STATE_VALUE => Family::MultiState,
        _ => Family::Other,
    }
}

/// A constant's name as tools write it: lower case with hyphens.
pub fn name_of(name: Option<&str>, raw: u32) -> String {
    match name {
        Some(name) => name.to_ascii_lowercase().replace('_', "-"),
        None => raw.to_string(),
    }
}

/// `analog-value`, `analogValue`, `Analog Value` and `ANALOG_VALUE` as one
/// name: upper case, words joined by underscores.
fn normal(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 4);
    let mut lower_before = false;
    for c in name.trim().chars() {
        if c == '-' || c == ' ' || c == '_' {
            out.push('_');
            lower_before = false;
            continue;
        }
        if c.is_ascii_uppercase() && lower_before {
            out.push('_');
        }
        lower_before = c.is_ascii_lowercase() || c.is_ascii_digit();
        out.push(c.to_ascii_uppercase());
    }
    out
}

fn object_type(name: &str) -> Option<ObjectType> {
    let lower = name.to_ascii_lowercase();
    if let Some((_, ty)) = SHORT.iter().find(|(s, _)| *s == lower) {
        return Some(*ty);
    }
    if let Ok(n) = name.parse::<u16>() {
        return (n < 1024).then(|| ObjectType::from_raw(n.into()));
    }
    let wanted = normal(name).replace("MULTISTATE", "MULTI_STATE");
    ObjectType::ALL_NAMED
        .iter()
        .find(|(n, _)| *n == wanted)
        .map(|(_, ty)| *ty)
}

fn property_id(name: &str) -> Option<PropertyIdentifier> {
    if let Ok(n) = name.parse::<u32>() {
        return Some(PropertyIdentifier::from_raw(n));
    }
    let wanted = normal(name);
    PropertyIdentifier::ALL_NAMED
        .iter()
        .find(|(n, _)| *n == wanted)
        .map(|(_, p)| *p)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(text: &str) -> String {
        Source::parse(text).unwrap().to_string()
    }

    #[test]
    fn the_ways_tools_write_an_object() {
        for text in [
            "AV3",
            "av3",
            "av:3",
            "AV 3",
            "analog-value:3",
            "analogValue,3",
            "ANALOG_VALUE 3",
            "Analog Value:3",
            "2:3",
        ] {
            assert_eq!(parsed(text), "AV3", "{text}");
        }
        assert_eq!(parsed("msv:2"), "MV2");
        assert_eq!(parsed("multistate-value:2"), "MV2");
        assert_eq!(parsed("BI0"), "BI0");
        assert_eq!(parsed("schedule:1"), "schedule:1");
        assert_eq!(parsed("trend-log:4.log-buffer"), "trend-log:4.log-buffer");
    }

    #[test]
    fn properties_and_elements() {
        let s = Source::parse("AI1.units").unwrap();
        assert_eq!(s.property, PropertyIdentifier::UNITS);
        assert!(!s.is_present_value());
        assert_eq!(s.kind(), None);
        assert_eq!(parsed("AI1.presentValue"), "AI1");
        assert_eq!(parsed("AI1.85"), "AI1");
        let s = Source::parse("MV2.state-text[1]").unwrap();
        assert_eq!(s.index, Some(1));
        assert_eq!(s.to_string(), "MV2.state-text[1]");
        assert_eq!(parsed("AO4.priority-array[8]"), "AO4.priority-array[8]");
        assert_eq!(parsed("AI1.high-limit"), "AI1.high-limit");
        assert_eq!(parsed("device:1001.object-name"), "device:1001.object-name");
    }

    #[test]
    fn status_flags_judge_present_values_of_the_usual_objects() {
        let flagged = |text: &str| Source::parse(text).unwrap().flagged();
        assert!(flagged("AI1") && flagged("BV2") && flagged("MSV3"));
        assert!(!flagged("AI1.units"), "a property other than the value");
        assert!(!flagged("schedule:1"), "an object of another kind");
    }

    #[test]
    fn kinds_from_the_object_type() {
        assert_eq!(Source::parse("AV1").unwrap().kind(), Some(Kind::Float32));
        assert_eq!(Source::parse("BO1").unwrap().kind(), Some(Kind::Bool));
        assert_eq!(Source::parse("MI1").unwrap().kind(), Some(Kind::Uint32));
        assert_eq!(Source::parse("schedule:1").unwrap().kind(), None);
    }

    #[test]
    fn mistakes_say_what_is_wrong() {
        for (text, says) in [
            ("", "give one"),
            ("AV", "type and instance"),
            ("3", "type and instance"),
            ("XY3", "not an object type"),
            ("AV4194303", "an instance is"),
            ("AV3.nonsense", "not a property"),
            ("AV3.units[x]", "array element"),
        ] {
            let e = Source::parse(text).unwrap_err();
            assert!(e.contains(says), "{text}: {e}");
        }
    }
}
