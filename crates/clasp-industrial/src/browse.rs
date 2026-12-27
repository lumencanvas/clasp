//! Looking through a device for points: what a server says it holds, to
//! pick points from instead of typing their sources. Only protocols whose
//! devices describe themselves browse (OPC UA); a Modbus device does not.

use clasp_bridge::BridgeSpec;
use clasp_core::Value;
use serde::Serialize;

/// The most nodes one look returns. A folder with more says so in
/// [`Browsed::more`].
pub const MOST_FOUND: usize = 1000;

/// One thing found on the device.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Found {
    /// Its source, as a point names it: for OPC UA a node id, by
    /// namespace URI when it is not in namespace 0.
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
    cfg!(feature = "opcua") && protocol == "opcua"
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
    #[cfg(feature = "opcua")]
    {
        let options = spec.options.clone().unwrap_or(serde_json::Value::Null);
        let settings = crate::opcua::Settings::from_options(&spec.addr, &options)?;
        crate::opcua::browse(&settings, at).await
    }
    #[cfg(not(feature = "opcua"))]
    {
        let _ = at;
        unreachable!("browses() is false without a browsing protocol")
    }
}
