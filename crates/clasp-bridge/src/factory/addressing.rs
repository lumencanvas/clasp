//! Where a bridge's signals live: its address namespace, and for Art-Net
//! the port address (net, subnet and universe) it listens to.

use super::Options;
use crate::error::{BridgeError, Result};

/// The namespace option, or `default`. A leading `/` is added if missing
/// (the app's forms show `artnet` as the example); a trailing one is
/// dropped. Refused: wildcards, empty segments and `/` alone, since every
/// address the bridge makes is the namespace plus more segments.
#[cfg_attr(
    not(any(
        feature = "osc",
        feature = "midi",
        feature = "artnet",
        feature = "dmx",
        feature = "websocket",
        feature = "http",
        feature = "socketio",
        feature = "sacn",
        feature = "mqtt"
    )),
    allow(dead_code)
)]
pub(super) fn namespace(options: Options, default: &str) -> Result<String> {
    let Some(raw) = options.text("namespace")? else {
        return Ok(default.to_string());
    };
    let trimmed = raw.trim().trim_end_matches('/');
    let namespace = if trimmed.starts_with('/') {
        trimmed.to_string()
    } else {
        format!("/{trimmed}")
    };
    let segments_ok = namespace[1..]
        .split('/')
        .all(|segment| !segment.is_empty() && !segment.contains(['*', '?', '[', '{', '#', '+']));
    if namespace.len() < 2 || !segments_ok {
        return Err(BridgeError::Other(format!(
            "namespace {raw:?} must be one or more address segments, such as /artnet"
        )));
    }
    Ok(namespace)
}

/// The Art-Net port addresses to listen to (empty for all). With `subnet`
/// or `net` given, `universe` is the universe within the subnet (0 to 15),
/// as the app's form and Art-Net consoles show it, and the port address is
/// net (0 to 127), subnet (0 to 15) and universe combined. Without them,
/// `universe` is the whole 15-bit port address, as before.
#[cfg_attr(not(feature = "artnet"), allow(dead_code))]
pub(super) fn artnet_universes(options: Options) -> Result<Vec<u16>> {
    let universe = options.u16("universe")?;
    let subnet = options.u16("subnet")?;
    let net = options.u16("net")?;
    if subnet.is_none() && net.is_none() {
        return Ok(universe.map(|u| vec![u]).unwrap_or_default());
    }
    let check = |name: &str, value: u16, max: u16| {
        if value > max {
            Err(BridgeError::Other(format!(
                "Art-Net {name} {value} is out of range (0 to {max})"
            )))
        } else {
            Ok(value)
        }
    };
    let net = check("net", net.unwrap_or(0), 127)?;
    let subnet = check("subnet", subnet.unwrap_or(0), 15)?;
    let universe = check("universe", universe.unwrap_or(0), 15)?;
    Ok(vec![(net << 8) | (subnet << 4) | universe])
}

#[cfg(test)]
#[path = "addressing_tests.rs"]
mod tests;
