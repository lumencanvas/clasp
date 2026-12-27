//! What a device offers, as an ANNOUNCE: each point's address, data type,
//! access, unit, range and description, so consoles and apps list the
//! points before a value arrives.

use clasp_core::{AnnounceMessage, SignalDefinition, SignalMeta, SignalType, Value};
use std::collections::HashMap;

use crate::config::Device;

/// The ANNOUNCE for `device`, saying the protocol and what is talked to.
pub fn announce(device: &Device, protocol: &str, target: &str) -> AnnounceMessage {
    let signals = device
        .points
        .iter()
        .map(|point| SignalDefinition {
            address: point.address.clone(),
            signal_type: SignalType::Param,
            datatype: Some(
                if point.scale.is_some() {
                    "f64"
                } else {
                    point.kind.announced()
                }
                .to_string(),
            ),
            access: Some(point.access.announced().to_string()),
            meta: Some(SignalMeta {
                unit: point.unit.clone(),
                range: point.range,
                default: None,
                description: point.description.clone(),
            }),
        })
        .collect();
    let meta = HashMap::from([
        ("protocol".to_string(), Value::String(protocol.to_string())),
        ("target".to_string(), Value::String(target.to_string())),
        ("status".to_string(), Value::String(device.status_address())),
    ]);
    AnnounceMessage {
        namespace: device.namespace.clone(),
        signals,
        meta: Some(meta),
    }
}
