//! Looking through a BACnet device: its objects, from its Object_List,
//! each with its name, present value, units, description and range; and
//! an object that is not a point (a schedule, a trend log), with all its
//! properties.

use bacnet_types::constructed::{PropertyReference, ReadAccessSpecification};
use bacnet_types::enums::{EngineeringUnits, ObjectType, PropertyIdentifier};
use bacnet_types::primitives::{ObjectIdentifier, PropertyValue};
use clasp_core::Value;

use super::read::{read, Answers};
use super::source::{family, name_of, Family, Source};
use super::{device_object, said, start, value, Client, Settings};
use crate::browse::{Browsed, Found, MOST_FOUND};
use crate::driver::Reading;

/// What one look asks of each object.
const ASKED: &[PropertyIdentifier] = &[
    PropertyIdentifier::OBJECT_NAME,
    PropertyIdentifier::PRESENT_VALUE,
    PropertyIdentifier::UNITS,
    PropertyIdentifier::DESCRIPTION,
    PropertyIdentifier::MIN_PRES_VALUE,
    PropertyIdentifier::MAX_PRES_VALUE,
];

/// Look through the device: its objects when `at` is `None`, an object's
/// properties when `at` names one.
pub async fn browse(settings: &Settings, at: Option<&str>) -> Result<Browsed, String> {
    let (mut client, to) = start(settings, 0).await?;
    let looked = look(&client, &to, settings, at).await;
    let _ = client.stop().await;
    looked
}

async fn look(
    client: &Client,
    to: &[u8; 6],
    settings: &Settings,
    at: Option<&str>,
) -> Result<Browsed, String> {
    match at.map(str::trim).filter(|a| !a.is_empty()) {
        None => objects(client, to, settings).await,
        Some(at) => {
            let source = Source::parse(at)?;
            properties(client, to, settings, source.object).await
        }
    }
}

/// The device's objects, as points where they have a present value.
async fn objects(client: &Client, to: &[u8; 6], settings: &Settings) -> Result<Browsed, String> {
    let (list, more) = object_list(client, to, settings).await?;
    let mut rpm = true;
    let mut found = Vec::with_capacity(list.len());
    for chunk in list.chunks(settings.batch) {
        let specs = chunk
            .iter()
            .map(|&object| ReadAccessSpecification {
                object_identifier: object,
                list_of_property_references: ASKED
                    .iter()
                    .map(|&p| PropertyReference {
                        property_identifier: p,
                        property_array_index: None,
                    })
                    .collect(),
            })
            .collect();
        let answers = read(client, to, &mut rpm, specs, &settings.addr)
            .await
            .map_err(|e| said(&e))?;
        found.extend(chunk.iter().map(|&object| described(object, &answers)));
    }
    Ok(Browsed {
        at: String::new(),
        found,
        more,
    })
}

/// The device's Object_List, without the device itself: whole, or an
/// element a request from a device that cannot send it whole. At most
/// [`MOST_FOUND`]; `true` when there were more.
async fn object_list(
    client: &Client,
    to: &[u8; 6],
    settings: &Settings,
) -> Result<(Vec<ObjectIdentifier>, bool), String> {
    let device = device_object(settings);
    let list = PropertyIdentifier::OBJECT_LIST;
    let ids = match client.read_property(to, device, list, None).await {
        Ok(ack) => match super::decode(&ack.property_value)? {
            PropertyValue::List(items) => items,
            one => vec![one],
        },
        Err(e) if super::is_link(&e) => return Err(said(&e)),
        Err(_) => {
            let count = client
                .read_property(to, device, list, Some(0))
                .await
                .map_err(|e| format!("reading its object list: {}", said(&e)))?;
            let count = match super::decode(&count.property_value)? {
                PropertyValue::Unsigned(n) => n as usize,
                other => return Err(format!("its object list's length is {other:?}")),
            };
            let mut items = Vec::new();
            for i in 1..=count.min(MOST_FOUND + 1) {
                let ack = client
                    .read_property(to, device, list, Some(i as u32))
                    .await
                    .map_err(|e| format!("reading its object list: {}", said(&e)))?;
                items.push(super::decode(&ack.property_value)?);
            }
            items
        }
    };
    let mut objects: Vec<ObjectIdentifier> = ids
        .into_iter()
        .filter_map(|v| match v {
            PropertyValue::ObjectIdentifier(oid) if oid.object_type() != ObjectType::DEVICE => {
                Some(oid)
            }
            _ => None,
        })
        .collect();
    let more = objects.len() > MOST_FOUND;
    objects.truncate(MOST_FOUND);
    Ok((objects, more))
}

/// What the answers say about `object`.
fn described(object: ObjectIdentifier, answers: &Answers) -> Found {
    let got = |p| answers.get(object, p, None).and_then(|a| a.as_ref().ok());
    let source = Source {
        object,
        property: PropertyIdentifier::PRESENT_VALUE,
        index: None,
    };
    let name = match got(PropertyIdentifier::OBJECT_NAME) {
        Some(PropertyValue::CharacterString(name)) if !name.trim().is_empty() => name.clone(),
        _ => source.to_string(),
    };
    let text = |p| match got(p) {
        Some(PropertyValue::CharacterString(s)) if !s.trim().is_empty() => Some(s.clone()),
        _ => None,
    };
    let number = |p| match got(p) {
        Some(PropertyValue::Real(f)) => Some(f64::from(*f)),
        Some(PropertyValue::Double(f)) => Some(*f),
        Some(PropertyValue::Unsigned(n)) => Some(*n as f64),
        Some(PropertyValue::Signed(n)) => Some((*n).into()),
        _ => None,
    };
    let present = got(PropertyIdentifier::PRESENT_VALUE);
    let unit = match got(PropertyIdentifier::UNITS) {
        Some(PropertyValue::Enumerated(n)) => unit(EngineeringUnits::from_raw(*n)),
        _ => None,
    };
    let range = number(PropertyIdentifier::MIN_PRES_VALUE)
        .zip(number(PropertyIdentifier::MAX_PRES_VALUE))
        .map(|(lo, hi)| [lo, hi]);
    let kind = family(object.object_type());
    let value = present.and_then(|v| match value::reading(v, &source, source.kind()) {
        Reading::Good(value) => Some(value),
        _ => None,
    });
    Found {
        source: source.to_string(),
        name,
        label: None,
        // An object with no present value is no point, but its
        // properties may be.
        class: if present.is_some() {
            "variable"
        } else {
            "object"
        },
        opens: present.is_none(),
        data_type: present.map(|v| value::type_name(v).to_string()),
        kind: None,
        readable: present.is_some(),
        writable: present.is_some() && commandable(object.object_type(), kind),
        value,
        unit,
        range,
        description: text(PropertyIdentifier::DESCRIPTION),
    }
}

/// Whether a present value can be written: an output's or a value
/// object's, not an input's (which is the field's to say).
fn commandable(ty: ObjectType, family: Family) -> bool {
    match ty {
        ObjectType::ANALOG_INPUT | ObjectType::BINARY_INPUT | ObjectType::MULTI_STATE_INPUT => {
            false
        }
        ObjectType::INTEGER_VALUE
        | ObjectType::POSITIVE_INTEGER_VALUE
        | ObjectType::LARGE_ANALOG_VALUE
        | ObjectType::CHARACTERSTRING_VALUE => true,
        _ => family != Family::Other,
    }
}

/// Every property of `object`, each a point.
async fn properties(
    client: &Client,
    to: &[u8; 6],
    settings: &Settings,
    object: ObjectIdentifier,
) -> Result<Browsed, String> {
    let all = vec![ReadAccessSpecification {
        object_identifier: object,
        list_of_property_references: vec![PropertyReference {
            property_identifier: PropertyIdentifier::ALL,
            property_array_index: None,
        }],
    }];
    let ack = client
        .read_property_multiple(to, all)
        .await
        .map_err(|e| format!("reading its properties: {}", said(&e)));
    let mut found = Vec::new();
    let at = Source {
        object,
        property: PropertyIdentifier::PRESENT_VALUE,
        index: None,
    };
    match ack {
        Ok(ack) => {
            for r in ack
                .list_of_read_access_results
                .into_iter()
                .flat_map(|o| o.list_of_results)
            {
                let Some(bytes) = r.property_value else {
                    continue;
                };
                let source = Source {
                    object,
                    property: r.property_identifier,
                    index: None,
                };
                let value = super::decode(&bytes).ok();
                let shown = value
                    .as_ref()
                    .and_then(|v| match value::reading(v, &source, None) {
                        Reading::Good(
                            value @ (Value::Bool(_)
                            | Value::Int(_)
                            | Value::Float(_)
                            | Value::String(_)),
                        ) => Some(value),
                        _ => None,
                    });
                let p = r.property_identifier;
                found.push(Found {
                    source: source.to_string(),
                    name: name_of(p.name(), p.to_raw()),
                    label: None,
                    class: "variable",
                    opens: false,
                    data_type: value.as_ref().map(|v| value::type_name(v).to_string()),
                    kind: None,
                    readable: true,
                    writable: false,
                    value: shown,
                    unit: None,
                    range: None,
                    description: None,
                });
            }
        }
        // A device without ReadPropertyMultiple (or ALL): the usual ones.
        Err(_) => {
            let specs = vec![ReadAccessSpecification {
                object_identifier: object,
                list_of_property_references: ASKED
                    .iter()
                    .map(|&p| PropertyReference {
                        property_identifier: p,
                        property_array_index: None,
                    })
                    .collect(),
            }];
            let mut rpm = false;
            let answers = read(client, to, &mut rpm, specs, &settings.addr)
                .await
                .map_err(|e| said(&e))?;
            found.push(described(object, &answers));
        }
    }
    found.truncate(MOST_FOUND);
    Ok(Browsed {
        at: at.to_string(),
        found,
        more: false,
    })
}

/// A unit as it is usually written, for the common ones; its BACnet
/// name otherwise. No units is none.
pub(super) fn unit(units: EngineeringUnits) -> Option<String> {
    use EngineeringUnits as U;
    let short = match units {
        U::NO_UNITS => return None,
        U::DEGREES_CELSIUS => "°C",
        U::DEGREES_FAHRENHEIT => "°F",
        U::DEGREES_KELVIN => "K",
        U::DELTA_DEGREES_FAHRENHEIT => "Δ°F",
        U::DELTA_DEGREES_KELVIN => "ΔK",
        U::PERCENT => "%",
        U::PERCENT_RELATIVE_HUMIDITY => "%RH",
        U::PARTS_PER_MILLION => "ppm",
        U::PASCALS => "Pa",
        U::KILOPASCALS => "kPa",
        U::BARS => "bar",
        U::INCHES_OF_WATER => "inH2O",
        U::POUNDS_FORCE_PER_SQUARE_INCH => "psi",
        U::VOLTS => "V",
        U::KILOVOLTS => "kV",
        U::MILLIVOLTS => "mV",
        U::AMPERES => "A",
        U::MILLIAMPERES => "mA",
        U::WATTS => "W",
        U::KILOWATTS => "kW",
        U::MEGAWATTS => "MW",
        U::KILOWATT_HOURS => "kWh",
        U::MEGAWATT_HOURS => "MWh",
        U::VOLT_AMPERES => "VA",
        U::KILOVOLT_AMPERES => "kVA",
        U::HERTZ => "Hz",
        U::POWER_FACTOR => "PF",
        U::LITERS_PER_SECOND => "L/s",
        U::LITERS_PER_MINUTE => "L/min",
        U::CUBIC_METERS_PER_HOUR => "m³/h",
        U::CUBIC_FEET_PER_MINUTE => "cfm",
        U::US_GALLONS_PER_MINUTE => "gpm",
        U::METERS_PER_SECOND => "m/s",
        U::FEET_PER_MINUTE => "fpm",
        U::REVOLUTIONS_PER_MINUTE => "rpm",
        U::SECONDS => "s",
        U::MINUTES => "min",
        U::HOURS => "h",
        U::LUXES => "lx",
        U::CUBIC_METERS => "m³",
        U::LITERS => "L",
        U::KILOGRAMS => "kg",
        other => return Some(name_of(other.name(), other.to_raw())),
    };
    Some(short.to_string())
}
