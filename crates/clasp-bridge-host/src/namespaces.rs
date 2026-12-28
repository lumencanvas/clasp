//! Gateways keep to namespaces of their own.
//!
//! A gateway (Modbus, OPC UA, S7, a Sparkplug host, Zigbee2MQTT) publishes its device's
//! values under its namespace with its status at `_status`, and takes a
//! write there as one for the device: one it refuses gets the device's
//! value put back. Two gateways in one namespace would overwrite each
//! other's status, and two with a point at the same address would each
//! take the other's values as writes and refuse them. So no two running
//! gateways share a namespace. One inside another's is left alone: their
//! points meet only if the outer one names a point inside the inner one.

use crate::HostedBridge;

/// The bridges that publish a device under their namespace.
const GATEWAYS: &[&str] = &[
    "modbus",
    "modbus-rtu",
    "opcua",
    "s7",
    "melsec",
    "fins",
    "logix",
    "ads",
    "bacnet",
    "sparkplug",
    "zigbee2mqtt",
    "zwave-js-ui",
    "chirpstack",
    "ttn",
    "mtconnect",
    "knx",
    "iec104",
    "iec61850",
    "iec61850-goose",
    "can",
    "j1939",
    "canopen",
    "mbus",
    "opcua-pubsub",
];

/// The namespace `bridge` publishes in, if it is a gateway.
fn gateway_namespace(bridge: &HostedBridge) -> Option<String> {
    if !GATEWAYS.contains(&bridge.protocol.as_str()) {
        return None;
    }
    let given = bridge
        .options
        .get("namespace")
        .and_then(|v| v.as_str())
        .filter(|ns| !ns.trim().is_empty())
        .map(str::to_string);
    let namespace = given.or_else(|| {
        crate::protocols()
            .into_iter()
            .find(|p| p.name == bridge.protocol)
            .map(|p| p.namespace.to_string())
    })?;
    // As the gateway takes it: `plant/press` is `/plant/press`.
    let namespace = namespace.trim().trim_end_matches('/');
    Some(if namespace.starts_with('/') {
        namespace.to_string()
    } else {
        format!("/{namespace}")
    })
}

/// Why `bridge` may not run beside `others` (it is left out of them by
/// id): another running gateway publishes in its namespace.
pub fn namespace_taken(bridge: &HostedBridge, others: &[HostedBridge]) -> Option<String> {
    if !bridge.enabled {
        return None;
    }
    let mine = gateway_namespace(bridge)?;
    let other = others
        .iter()
        .filter(|o| o.id != bridge.id && o.enabled)
        .find(|o| gateway_namespace(o).as_deref() == Some(mine.as_str()))?;
    let shown = if mine.is_empty() { "/" } else { mine.as_str() };
    Some(format!(
        "bridge {} publishes in {shown} already: give {} a namespace of its own, such as {mine}/{}",
        other.id, bridge.id, bridge.id
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bridge(id: &str, protocol: &str, namespace: Option<&str>) -> HostedBridge {
        let mut options = serde_json::Map::new();
        if let Some(ns) = namespace {
            options.insert("namespace".into(), ns.into());
        }
        HostedBridge {
            id: id.into(),
            label: None,
            protocol: protocol.into(),
            addr: None,
            output: None,
            options,
            enabled: true,
        }
    }

    #[test]
    fn two_gateways_may_not_share_a_namespace() {
        let osc = bridge("osc", "osc", Some("/plant/line1"));
        let mut other = bridge("line1", "osc", Some("/plant/line1/"));
        let mut mine = bridge("plc", "osc", Some("/plant/line1"));
        // Bridges that are not gateways do not count.
        assert_eq!(namespace_taken(&mine, &[osc.clone(), other.clone()]), None);
        if crate::protocol_names().contains(&"modbus") {
            other.protocol = "modbus".into();
            mine.protocol = "modbus".into();
            let why = namespace_taken(&mine, &[osc, other.clone()]).unwrap();
            assert!(
                why.contains("bridge line1 publishes in /plant/line1"),
                "{why}"
            );
            assert!(why.contains("/plant/line1/plc"), "{why}");
            // The same bridge saved again is not its own clash.
            assert_eq!(namespace_taken(&other, &[other.clone()]), None);
            // A switched off bridge holds no namespace.
            other.enabled = false;
            assert_eq!(namespace_taken(&mine, &[other.clone()]), None);
            other.enabled = true;
            // One inside the other is left alone.
            mine.options
                .insert("namespace".into(), "/plant/line1/plc".into());
            assert_eq!(namespace_taken(&mine, &[other.clone()]), None);
            // Left out, it is the protocol's own.
            let a = bridge("a", "modbus", None);
            let b = bridge("b", "modbus", Some("/modbus"));
            assert!(namespace_taken(&a, &[b]).is_some());
            // Without its leading slash it is the same namespace.
            let c = bridge("c", "modbus", Some("plant/press"));
            let d = bridge("d", "modbus", Some("/plant/press"));
            assert!(namespace_taken(&c, &[d]).is_some());
        }
    }
}
