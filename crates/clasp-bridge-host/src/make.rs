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
