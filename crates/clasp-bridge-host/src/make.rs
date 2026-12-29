//! Which crate builds a bridge: the industrial protocols (Modbus, OPC UA)
//! come from `clasp-industrial`, the rest from `clasp-bridge`.

use clasp_bridge::{Bridge, BridgeSpec};

/// The protocols this build can bridge.
pub fn protocol_names() -> Vec<&'static str> {
    #[allow(unused_mut)]
    let mut names = clasp_bridge::factory::protocols();
    #[cfg(feature = "industrial")]
    names.extend(clasp_industrial::protocols());
    names
}

/// Build (but do not start) the bridge `spec` describes.
pub fn create_bridge(spec: BridgeSpec) -> clasp_bridge::Result<Box<dyn Bridge>> {
    #[cfg(feature = "industrial")]
    if clasp_industrial::handles(&spec.protocol) {
        return clasp_industrial::create_bridge(spec);
    }
    clasp_bridge::create_bridge(spec)
}

/// Whether a bridge of `protocol` can look through its device for points
/// (an OPC UA server can; a Modbus device cannot).
pub fn browses(protocol: &str) -> bool {
    #[cfg(feature = "industrial")]
    return clasp_industrial::browses(protocol);
    #[cfg(not(feature = "industrial"))]
    {
        let _ = protocol;
        false
    }
}

/// Look through the device `bridge` connects to, at `at` (a source; the
/// device's top when `None`), connecting as the bridge would, and let go.
/// The answer is a `clasp_industrial::Browsed` as JSON. Only the
/// bridge's connection options need to be right: its points may still be
/// empty.
pub async fn browse(
    bridge: &crate::HostedBridge,
    at: Option<&str>,
) -> Result<serde_json::Value, String> {
    if !browses(&bridge.protocol) {
        return Err(format!(
            "the {} bridge cannot look through its device",
            bridge.protocol
        ));
    }
    #[cfg(feature = "industrial")]
    {
        let spec = bridge.spec().map_err(|e| e.to_string())?;
        let found = clasp_industrial::browse(&spec, at).await?;
        serde_json::to_value(found).map_err(|e| e.to_string())
    }
    #[cfg(not(feature = "industrial"))]
    {
        let _ = at;
        unreachable!("browses() is false without industrial protocols")
    }
}
