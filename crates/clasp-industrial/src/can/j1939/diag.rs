//! The J1939 messages the gateway reads by itself: trouble codes and
//! lamps (DM1, DM2), a node's NAME from its address claim, and the
//! vehicle identification number.

use clasp_core::Value;
use std::collections::{BTreeMap, HashMap};
use tokio::time::Instant;

/// A DM1 or DM2 message: its four lamps, on or not, and its trouble
/// codes, each a suspect parameter (SPN), how it failed (FMI) and how
/// many times.
pub fn faults(data: &[u8]) -> Value {
    let lamps = data.first().copied().unwrap_or(0);
    let on = |shift: u8| Value::Bool((lamps >> shift) & 3 == 1);
    let mut codes = Vec::new();
    for dtc in data.get(2..).unwrap_or_default().as_chunks::<4>().0 {
        let spn = u32::from(dtc[0]) | (u32::from(dtc[1]) << 8) | ((u32::from(dtc[2]) >> 5) << 16);
        let fmi = dtc[2] & 0x1F;
        // All zeros says there are none; all ones fills the frame.
        if (spn == 0 && fmi == 0) || (spn == 0x7FFFF && fmi == 0x1F) {
            continue;
        }
        codes.push(Value::Map(HashMap::from([
            ("spn".to_string(), Value::Int(spn.into())),
            ("fmi".to_string(), Value::Int(fmi.into())),
            ("count".to_string(), Value::Int((dtc[3] & 0x7F).into())),
        ])));
    }
    Value::Map(HashMap::from([
        ("malfunction".to_string(), on(6)),
        ("red_stop".to_string(), on(4)),
        ("amber_warning".to_string(), on(2)),
        ("protect".to_string(), on(0)),
        ("codes".to_string(), Value::Array(codes)),
    ]))
}

/// A node's NAME, from its address claim, field by field.
pub fn claim(data: &[u8]) -> Option<Value> {
    let bytes: [u8; 8] = data.get(..8)?.try_into().ok()?;
    let name = u64::from_le_bytes(bytes);
    let field = |shift: u32, bits: u32| Value::Int(((name >> shift) & ((1 << bits) - 1)) as i64);
    Some(Value::Map(HashMap::from([
        ("name".to_string(), Value::String(format!("{name:016X}"))),
        ("identity".to_string(), field(0, 21)),
        ("manufacturer".to_string(), field(21, 11)),
        ("ecu_instance".to_string(), field(32, 3)),
        ("function_instance".to_string(), field(35, 5)),
        ("function".to_string(), field(40, 8)),
        ("vehicle_system".to_string(), field(49, 7)),
        ("vehicle_system_instance".to_string(), field(56, 4)),
        ("industry_group".to_string(), field(60, 3)),
        (
            "arbitrary_address".to_string(),
            Value::Bool(name >> 63 == 1),
        ),
    ])))
}

/// The vehicle identification number: text up to the `*` that ends it.
pub fn vin(data: &[u8]) -> Option<String> {
    let text: String = data
        .iter()
        .take_while(|b| **b != b'*')
        .map(|b| *b as char)
        .collect();
    let text = text.trim_matches(|c: char| c == '\0' || c == '\u{ff}' || c.is_whitespace());
    (!text.is_empty() && text.chars().all(|c| c.is_ascii_graphic())).then(|| text.to_string())
}

/// Each source address's last value, as a map by address.
pub fn by_address(each: &BTreeMap<u8, (Value, Instant)>) -> Value {
    Value::Map(
        each.iter()
            .map(|(sa, (value, _))| (sa.to_string(), value.clone()))
            .collect(),
    )
}
