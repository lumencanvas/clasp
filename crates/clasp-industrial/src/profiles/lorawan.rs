//! What ChirpStack and The Things Stack share: an uplink's decoded fields
//! as points, the radio's view of it, and a downlink from a write.

use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use clasp_core::Value;
use serde_json::{json, Value as Json};

use super::json::{to_json, to_value};
use super::Spec;

/// The folder of the points the network says about each uplink.
pub const RADIO: &str = "lorawan";

/// The most folders a decoded field is put under.
const DEEPEST: usize = 4;

/// The point a downlink is written to.
pub fn downlink_key() -> String {
    format!("{RADIO}/downlink")
}

/// The points every LoRaWAN device has, with their units.
pub fn radio_points() -> Vec<Spec> {
    let point = |name: &str, datatype: &'static str, unit: Option<&str>, about: &str| Spec {
        unit: unit.map(str::to_string),
        description: Some(about.to_string()),
        ..Spec::read(&format!("{RADIO}/{name}"), datatype)
    };
    vec![
        point(
            "rssi",
            "f64",
            Some("dBm"),
            "Signal strength of the last uplink, at the best gateway",
        ),
        point(
            "snr",
            "f64",
            Some("dB"),
            "Signal to noise ratio of the last uplink, at the best gateway",
        ),
        point(
            "gateways",
            "i64",
            None,
            "How many gateways heard the last uplink",
        ),
        point("frame", "i64", None, "The last uplink's frame counter"),
        point("port", "i64", None, "The last uplink's port"),
        point(
            "payload",
            "bytes",
            None,
            "The last uplink's bytes, as the device sent them",
        ),
        point("seen", "string", None, "When the last uplink was received"),
        Spec {
            readable: false,
            writable: true,
            description: Some(
                "A downlink: bytes, hex text, or a map of port, data (bytes or hex), \
                 object (for the device's codec) and confirmed"
                    .into(),
            ),
            ..Spec::read(&downlink_key(), "map")
        },
    ]
}

/// A decoded payload's fields, each a point; objects within it become
/// folders.
pub fn fields(decoded: &Json, out: &mut Vec<(String, Result<Value, String>)>) {
    flatten("", decoded, 0, out);
}

fn flatten(
    prefix: &str,
    json: &Json,
    depth: usize,
    out: &mut Vec<(String, Result<Value, String>)>,
) {
    match json {
        Json::Object(map) if depth < DEEPEST => {
            for (key, value) in map {
                let key = key.replace('/', "_");
                let path = if prefix.is_empty() {
                    key
                } else {
                    format!("{prefix}/{key}")
                };
                flatten(&path, value, depth + 1, out);
            }
        }
        _ if prefix.is_empty() => out.push(("value".into(), Ok(to_value(json)))),
        _ => out.push((prefix.to_string(), Ok(to_value(json)))),
    }
}

/// What the radio says of an uplink: each gateway's rssi and snr, the
/// frame counter, port, bytes (base64) and time.
pub struct Radio<'a> {
    pub gateways: &'a [Json],
    pub rssi: &'a str,
    pub snr: &'a str,
    pub frame: Option<i64>,
    pub port: Option<i64>,
    pub payload: Option<&'a str>,
    pub seen: Option<&'a str>,
}

impl Radio<'_> {
    pub fn values(&self, out: &mut Vec<(String, Result<Value, String>)>) {
        let at = |name: &str| format!("{RADIO}/{name}");
        let best = self
            .gateways
            .iter()
            .filter_map(|g| {
                Some((
                    g.get(self.rssi)?.as_f64()?,
                    g.get(self.snr).and_then(Json::as_f64),
                ))
            })
            .max_by(|a, b| a.0.total_cmp(&b.0));
        if let Some((rssi, snr)) = best {
            out.push((at("rssi"), Ok(Value::Float(rssi))));
            if let Some(snr) = snr {
                out.push((at("snr"), Ok(Value::Float(snr))));
            }
        }
        out.push((at("gateways"), Ok(Value::Int(self.gateways.len() as i64))));
        // Fields at their default are left out of the JSON: a counter of 0.
        out.push((at("frame"), Ok(Value::Int(self.frame.unwrap_or(0)))));
        if let Some(port) = self.port {
            out.push((at("port"), Ok(Value::Int(port))));
        }
        if let Some(payload) = self.payload {
            let got = STANDARD
                .decode(payload)
                .map(Value::Bytes)
                .map_err(|e| format!("the payload is not base64: {e}"));
            out.push((at("payload"), got));
        }
        if let Some(seen) = self.seen {
            out.push((at("seen"), Ok(Value::String(seen.to_string()))));
        }
    }
}

/// A downlink, as a write gives it.
#[derive(Clone, Debug, PartialEq)]
pub struct Downlink {
    pub port: u8,
    /// Bytes for the device, or a value for the network's codec to encode.
    pub data: Result<Vec<u8>, Json>,
    pub confirmed: bool,
}

impl Downlink {
    /// The bytes as base64, or the object.
    pub fn body(&self) -> (&'static str, Json) {
        match &self.data {
            Ok(bytes) => ("data", json!(STANDARD.encode(bytes))),
            Err(object) => ("object", object.clone()),
        }
    }
}

/// The downlink `value` asks for: bytes or hex text on port 1, or a map
/// of `port`, `data` or `object`, and `confirmed`.
pub fn downlink(value: &Value) -> Result<Downlink, String> {
    let plain = |data| Downlink {
        port: 1,
        data: Ok(data),
        confirmed: false,
    };
    match value {
        Value::Bytes(bytes) => Ok(plain(bytes.clone())),
        Value::String(s) => hex(s).map(plain),
        Value::Map(map) => {
            let port = match map.get("port").or_else(|| map.get("f_port")) {
                None => 1,
                Some(p) => p
                    .as_i64()
                    .filter(|p| (1..=223).contains(p))
                    .ok_or("a downlink's port must be 1 to 223")? as u8,
            };
            let confirmed = match map.get("confirmed") {
                None => false,
                Some(Value::Bool(b)) => *b,
                Some(_) => return Err("confirmed must be true or false".into()),
            };
            let data = match (map.get("data"), map.get("object")) {
                (Some(_), Some(_)) => {
                    return Err("a downlink has data or an object, not both".into())
                }
                (Some(Value::Bytes(bytes)), None) => Ok(bytes.clone()),
                (Some(Value::String(s)), None) => Ok(hex(s)?),
                (Some(Value::Array(list)), None) => Ok(list
                    .iter()
                    .map(|b| b.as_i64().and_then(|b| u8::try_from(b).ok()))
                    .collect::<Option<Vec<u8>>>()
                    .ok_or("a downlink's data list must hold bytes, 0 to 255")?),
                (Some(_), None) => return Err("a downlink's data must be bytes or hex text".into()),
                (None, Some(object)) => Err(to_json(object)),
                (None, None) => return Err("a downlink needs data or an object".into()),
            };
            Ok(Downlink {
                port,
                data,
                confirmed,
            })
        }
        _ => Err("a downlink must be bytes, hex text, or a map of port and data or object".into()),
    }
}

fn hex(text: &str) -> Result<Vec<u8>, String> {
    let digits: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    let digits = digits.strip_prefix("0x").unwrap_or(&digits);
    if digits.len() % 2 != 0 || !digits.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(format!("{text:?} is not hex bytes, such as 01ff"));
    }
    Ok((0..digits.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&digits[i..i + 2], 16).expect("hex digits"))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn decoded_fields_become_points_and_folders() {
        let mut out = Vec::new();
        fields(
            &json!({"temperature": 21.5, "air": {"co2": 600}, "a/b": true}),
            &mut out,
        );
        out.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(
            out,
            vec![
                ("a_b".into(), Ok(Value::Bool(true))),
                ("air/co2".into(), Ok(Value::Int(600))),
                ("temperature".into(), Ok(Value::Float(21.5))),
            ]
        );
        let mut out = Vec::new();
        fields(&json!(7), &mut out);
        assert_eq!(out, vec![("value".into(), Ok(Value::Int(7)))]);
    }

    #[test]
    fn downlinks_take_bytes_hex_or_a_map() {
        assert_eq!(
            downlink(&Value::String("01 FF".into())).unwrap().data,
            Ok(vec![1, 255])
        );
        assert!(downlink(&Value::String("abc".into())).is_err());
        let map = |pairs: Vec<(&str, Value)>| {
            Value::Map(
                pairs
                    .into_iter()
                    .map(|(k, v)| (k.to_string(), v))
                    .collect::<HashMap<_, _>>(),
            )
        };
        let d = downlink(&map(vec![
            ("port", Value::Int(10)),
            ("data", Value::Bytes(vec![7])),
            ("confirmed", Value::Bool(true)),
        ]))
        .unwrap();
        assert_eq!(
            (d.port, d.confirmed, d.body()),
            (10, true, ("data", json!("Bw==")))
        );
        let d = downlink(&map(vec![(
            "object",
            map(vec![("open", Value::Bool(true))]),
        )]))
        .unwrap();
        assert_eq!(d.body(), ("object", json!({"open": true})));
        assert!(downlink(&map(vec![
            ("port", Value::Int(0)),
            ("data", Value::Bytes(vec![]))
        ]))
        .is_err());
        assert!(downlink(&map(vec![])).is_err());
        assert!(downlink(&Value::Int(3)).is_err());
    }
}
