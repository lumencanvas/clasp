//! Looking through a device for points: what a server says it holds, to
//! pick points from instead of typing their sources. Only protocols whose
//! devices describe themselves browse (OPC UA, Logix, ADS, BACnet, an
//! M-Bus bus, searched for meters, a CANopen bus, asked for its nodes,
//! and OPC UA PubSub, listened to for a while); a Modbus device does not.

use clasp_bridge::BridgeSpec;
use clasp_core::Value;
use serde::Serialize;

/// The most nodes one look returns. A folder with more says so in
/// [`Browsed::more`].
pub const MOST_FOUND: usize = 1000;

/// One thing found on the device.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Found {
    /// Its source, as a point names it: for OPC UA a node id, by
    /// namespace URI when it is not in namespace 0; for Logix a tag's
    /// name.
    pub source: String,
    /// Its name on the device, suggested as the point's name.
    pub name: String,
    /// What the device shows for it, when that differs from the name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// `folder`, `object` or `variable`. Only a variable is a point.
    pub class: &'static str,
    /// Whether it holds more to look through.
    pub opens: bool,
    /// The device's name for its type, such as `Double`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data_type: Option<String>,
    /// The `type` a point of it needs, when its value alone would not say:
    /// `string` for a Logix string type of the program's own, which reads
    /// as a structure otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<&'static str>,
    pub readable: bool,
    pub writable: bool,
    /// Its value now, when it could be read and carried.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub range: Option<[f64; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// What one look found.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Browsed {
    /// Where it looked, as a source.
    pub at: String,
    pub found: Vec<Found>,
    /// There was more than [`MOST_FOUND`].
    pub more: bool,
}

/// Whether `protocol`'s devices can be looked through in this build.
pub fn browses(protocol: &str) -> bool {
    (cfg!(feature = "opcua") && protocol == "opcua")
        || (cfg!(feature = "logix") && protocol == "logix")
        || (cfg!(feature = "ads") && protocol == "ads")
        || (cfg!(feature = "bacnet") && protocol == "bacnet")
        || (cfg!(feature = "iec61850") && protocol == "iec61850")
        || (cfg!(feature = "iec61850-goose") && protocol == "iec61850-goose")
        || (cfg!(feature = "mbus") && protocol == "mbus")
        || (cfg!(feature = "can") && protocol == "canopen")
        || (cfg!(feature = "opcua-pubsub") && protocol == "opcua-pubsub")
}

/// Look through the device `spec` names, at `at` (a source; the device's
/// top when `None`), with the settings `spec` would run with. Connects,
/// looks and lets go.
pub async fn browse(spec: &BridgeSpec, at: Option<&str>) -> Result<Browsed, String> {
    if !browses(&spec.protocol) {
        return Err(format!(
            "{} devices cannot be looked through",
            spec.protocol
        ));
    }
    let options = spec.options.clone().unwrap_or(serde_json::Value::Null);
    #[cfg(feature = "opcua")]
    if spec.protocol == "opcua" {
        let settings = crate::opcua::Settings::from_options(&spec.addr, &options)?;
        return crate::opcua::browse(&settings, at).await;
    }
    #[cfg(feature = "logix")]
    if spec.protocol == "logix" {
        let settings = crate::logix::Settings::from_options(&spec.addr, &options)?;
        return crate::logix::browse(&settings, at).await;
    }
    #[cfg(feature = "ads")]
    if spec.protocol == "ads" {
        let settings = crate::ads::Settings::from_options(&spec.addr, &options)?;
        return crate::ads::browse(&settings, at).await;
    }
    #[cfg(feature = "bacnet")]
    if spec.protocol == "bacnet" {
        let settings = crate::bacnet::Settings::from_options(&spec.addr, &options)?;
        return crate::bacnet::browse(&settings, at).await;
    }
    #[cfg(feature = "iec61850")]
    if spec.protocol == "iec61850" {
        let settings = crate::iec61850::Settings::from_options(&spec.addr, &options)?;
        return crate::iec61850::browse(&settings, at).await;
    }
    #[cfg(feature = "iec61850-goose")]
    if spec.protocol == "iec61850-goose" {
        let settings = crate::iec61850::goose::Settings::from_options(&spec.addr, &options)?;
        return crate::iec61850::goose::browse(&settings, at).await;
    }
    #[cfg(feature = "mbus")]
    if spec.protocol == "mbus" {
        let settings = crate::mbus::Settings::from_options(&spec.addr, &options)?;
        return crate::mbus::browse(&settings, &options, at).await;
    }
    #[cfg(feature = "can")]
    if spec.protocol == "canopen" {
        let settings = crate::can::canopen::Settings::from_options(&spec.addr, &options)?;
        return crate::can::canopen::browse(&settings, at).await;
    }
    #[cfg(feature = "opcua-pubsub")]
    if spec.protocol == "opcua-pubsub" {
        let settings = crate::pubsub::Settings::from_options(&spec.id, &spec.addr, &options)?;
        return crate::pubsub::browse(&settings, at).await;
    }
    let _ = (at, options);
    unreachable!("browses() is false without a browsing protocol")
}

/// A point name for something found: lower case letters, digits, `_`,
/// `-` and `.`, not one in `taken` (which it joins).
pub fn point_name(name: &str, taken: &mut std::collections::HashSet<String>) -> String {
    let mut base = String::new();
    for c in name.to_lowercase().chars() {
        if c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.') {
            base.push(c);
        } else if !base.ends_with('_') {
            base.push('_');
        }
    }
    let base: String = base
        .trim_matches(|c| matches!(c, '_' | '-' | '.'))
        .chars()
        .take(60)
        .collect();
    let base = if base.is_empty() {
        "point".to_string()
    } else {
        base
    };
    let mut name = base.clone();
    let mut n = 2;
    while taken.contains(&name) {
        name = format!("{base}_{n}");
        n += 1;
    }
    taken.insert(name.clone());
    name
}

/// The variables in `found` as a points CSV, as `points_csv` reads it:
/// read only (write only if they cannot be read), with the unit, range
/// and description the device gives.
pub fn points_csv(found: &[Found]) -> String {
    fn cell(text: &str) -> String {
        if text.contains([',', '"', '\n', '\r']) {
            format!("\"{}\"", text.replace('"', "\"\""))
        } else {
            text.to_string()
        }
    }
    let mut taken = std::collections::HashSet::new();
    let mut out = String::from("name,source,type,unit,min,max,access,description\n");
    for f in found.iter().filter(|f| f.class == "variable") {
        let (min, max) = f.range.map_or((String::new(), String::new()), |[lo, hi]| {
            (lo.to_string(), hi.to_string())
        });
        let access = if !f.readable && f.writable {
            "write"
        } else {
            ""
        };
        let said = f
            .description
            .clone()
            .or_else(|| f.label.clone())
            .unwrap_or_default();
        let row = [
            point_name(&f.name, &mut taken),
            f.source.clone(),
            f.kind.unwrap_or_default().to_string(),
            f.unit.clone().unwrap_or_default(),
            min,
            max,
            access.to_string(),
            said,
        ];
        out.push_str(&row.iter().map(|c| cell(c)).collect::<Vec<_>>().join(","));
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn variable(name: &str, source: &str) -> Found {
        Found {
            source: source.into(),
            name: name.into(),
            label: None,
            class: "variable",
            opens: false,
            data_type: Some("Double".into()),
            kind: None,
            readable: true,
            writable: false,
            value: None,
            unit: None,
            range: None,
            description: None,
        }
    }

    #[test]
    fn names_are_made_safe_and_unique() {
        let mut taken = std::collections::HashSet::new();
        assert_eq!(point_name("Temp", &mut taken), "temp");
        assert_eq!(point_name("temp", &mut taken), "temp_2");
        assert_eq!(
            point_name("Line 1 / Speed (rpm)", &mut taken),
            "line_1_speed_rpm"
        );
        assert_eq!(point_name("***", &mut taken), "point");
    }

    #[test]
    fn variables_become_a_points_csv_that_reads_back() {
        let mut temp = variable("Temp", "nsu=urn:plant;s=Temp");
        temp.unit = Some("\u{b0}C".into());
        temp.range = Some([0.0, 50.0]);
        temp.description = Some("Oven, top".into());
        let mut cmd = variable("Cmd", "ns=2;s=Cmd");
        cmd.readable = false;
        cmd.writable = true;
        let mut folder = variable("Line1", "ns=2;s=Line1");
        folder.class = "folder";
        let csv = points_csv(&[temp, cmd, folder]);
        assert_eq!(
            csv,
            "name,source,type,unit,min,max,access,description\n\
             temp,nsu=urn:plant;s=Temp,,\u{b0}C,0,50,,\"Oven, top\"\n\
             cmd,ns=2;s=Cmd,,,,,write,\n"
        );
        let points = crate::points_from_csv(&csv).unwrap();
        assert_eq!(points.len(), 2);
        assert_eq!(points[0].source, "nsu=urn:plant;s=Temp");
        assert_eq!(points[0].range, Some([0.0, 50.0]));
        assert_eq!(points[0].description.as_deref(), Some("Oven, top"));
    }
}
