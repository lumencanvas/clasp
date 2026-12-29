//! How a CANopen gateway takes part in the bus: the CAN link's settings,
//! at 125 kbit/s unless given, and what it does as the bus's client.

use serde::Deserialize;
use serde_json::Value as Json;
use std::sync::Arc;
use std::time::Duration;

use super::super::settings::Settings as Link;
use super::eds::{Dictionary, Files};
use super::source::node_id;

/// The options a CANopen gateway takes besides the common ones.
pub const OPTIONS: &[&str] = &[
    "eds",
    "bitrate",
    "serial_baud",
    "timeout_ms",
    "sdo_timeout_ms",
    "start",
    "sync_ms",
    "pdo",
];

/// The bit rate a CANopen bus runs at unless told: CiA 301's devices
/// commonly ship at 125 kbit/s.
const BITRATE: u32 = 125_000;

#[derive(Clone, Debug)]
pub struct Settings {
    pub link: Link,
    /// The nodes' EDS files, for their objects' names and types.
    pub eds: Files,
    /// How long a node's SDO server may take to answer.
    pub sdo_timeout: Duration,
    /// Put the nodes the points name in the operational state, so they
    /// send their PDOs, at the start and whenever one boots.
    pub start: bool,
    /// Send SYNC this often, for nodes whose PDOs go on SYNC.
    pub sync: Option<Duration>,
    /// Take objects a PDO carries from the PDO (off: every object is read
    /// with SDO).
    pub pdo: bool,
}

#[derive(Deserialize)]
struct Given {
    eds: Option<Json>,
    sdo_timeout_ms: Option<u64>,
    start: Option<bool>,
    sync_ms: Option<u64>,
    pdo: Option<bool>,
}

impl Settings {
    pub fn from_options(addr: &str, options: &Json) -> Result<Settings, String> {
        let mut link = serde_json::Map::new();
        let mut own = serde_json::Map::new();
        if let Json::Object(map) = options {
            for key in ["bitrate", "serial_baud", "timeout_ms"] {
                if let Some(v) = map.get(key) {
                    link.insert(key.into(), v.clone());
                }
            }
            for key in ["eds", "sdo_timeout_ms", "start", "sync_ms", "pdo"] {
                if let Some(v) = map.get(key) {
                    own.insert(key.into(), v.clone());
                }
            }
        }
        link.entry("bitrate").or_insert(Json::from(BITRATE));
        let link = Link::from_options(addr, &Json::Object(link))?;
        let g: Given =
            serde_json::from_value(Json::Object(own)).map_err(|e| format!("options: {e}"))?;
        let eds = files(g.eds.as_ref())?;
        Ok(Settings {
            link,
            eds,
            sdo_timeout: Duration::from_millis(g.sdo_timeout_ms.unwrap_or(500).clamp(20, 10_000)),
            start: g.start.unwrap_or(false),
            sync: g
                .sync_ms
                .filter(|ms| *ms > 0)
                .map(|ms| Duration::from_millis(ms.max(1))),
            pdo: g.pdo.unwrap_or(true),
        })
    }

    pub fn describe(&self) -> String {
        self.link.describe().replacen("can", "canopen", 1)
    }
}

/// The EDS files `eds` gives: the text of one, for every node, or an
/// object of them by node, `{"5": "...", "6": "..."}`, with `*` for the
/// rest.
fn files(eds: Option<&Json>) -> Result<Files, String> {
    let parse = |label: &str, text: &str| {
        Dictionary::parse(text)
            .map(Arc::new)
            .map_err(|e| format!("eds{label}: {e}"))
    };
    let mut files = Files::default();
    match eds {
        None | Some(Json::Null) => {}
        Some(Json::String(text)) if text.trim().is_empty() => {}
        Some(Json::String(text)) => files.every = Some(parse("", text)?),
        Some(Json::Object(map)) => {
            for (key, text) in map {
                let Json::String(text) = text else {
                    return Err(format!("eds {key}: give the EDS file's text"));
                };
                if key.trim() == "*" {
                    files.every = Some(parse(" *", text)?);
                } else {
                    let node = node_id(key).map_err(|e| format!("eds: {e}"))?;
                    files
                        .by_node
                        .insert(node, parse(&format!(" {node}"), text)?);
                }
            }
        }
        Some(_) => {
            return Err(
                "eds: give the EDS file's text, or an object of them by node: {\"5\": \"...\"}"
                    .into(),
            )
        }
    }
    Ok(files)
}
