//! What a MELSEC bridge's options say: where the PLC is and how its port
//! for MC protocol is set.

use serde::Deserialize;
use std::time::Duration;

use melsec::{Code, Frame, Options, Series, Target, Transport};

/// The options a MELSEC bridge reads.
pub const OPTIONS: &[&str] = &[
    "series",
    "transport",
    "frame",
    "code",
    "network",
    "station",
    "module_io",
    "timeout_ms",
];

/// A PLC, as configured.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// `host:port`.
    pub addr: String,
    pub options: Options,
}

#[derive(Deserialize)]
struct Given {
    series: Option<String>,
    transport: Option<String>,
    frame: Option<String>,
    code: Option<String>,
    network: Option<u8>,
    station: Option<u8>,
    module_io: Option<serde_json::Value>,
    timeout_ms: Option<u64>,
}

impl Settings {
    /// The settings for the PLC at `addr`, which must name the port its
    /// Ethernet settings open for MC protocol: there is no standard one.
    pub fn from_options(addr: &str, options: &serde_json::Value) -> Result<Settings, String> {
        let mine: serde_json::Map<_, _> = options
            .as_object()
            .map(|map| {
                map.iter()
                    .filter(|(k, _)| OPTIONS.contains(&k.as_str()))
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect()
            })
            .unwrap_or_default();
        let g: Given = serde_json::from_value(serde_json::Value::Object(mine))
            .map_err(|e| format!("options: {e}"))?;
        let addr = addr.trim();
        if addr.is_empty() {
            return Err("give the PLC's address and port, such as 192.168.3.39:5000".into());
        }
        let has_port = addr
            .rsplit_once(':')
            .is_some_and(|(_, port)| port.parse::<u16>().is_ok())
            && !addr.ends_with(']');
        if !has_port {
            return Err(format!(
                "give the port the PLC opens for MC protocol (SLMP) in its Ethernet settings, \
                 such as {addr}:5000"
            ));
        }
        let lower = |s: &Option<String>| s.as_deref().map(str::to_ascii_lowercase);
        let transport = match lower(&g.transport).as_deref() {
            None | Some("tcp") => Transport::Tcp,
            Some("udp") => Transport::Udp,
            Some(other) => return Err(format!("transport {other:?} is tcp or udp")),
        };
        let frame = match lower(&g.frame).as_deref() {
            None | Some("3e") => Frame::E3,
            Some("4e") => Frame::E4,
            Some(other) => return Err(format!("frame {other:?} is 3e or 4e")),
        };
        let code = match lower(&g.code).as_deref() {
            None | Some("binary") => Code::Binary,
            Some("ascii") => Code::Ascii,
            Some(other) => return Err(format!("code {other:?} is binary or ascii")),
        };
        let series = match &g.series {
            None => Series::Q,
            Some(text) => Series::parse(text)?,
        };
        let mut target = Target::default();
        if let Some(network) = g.network {
            target.network = network;
        }
        if let Some(station) = g.station {
            target.station = station;
        }
        if let Some(io) = &g.module_io {
            target.module_io = module_io(io)?;
        }
        Ok(Settings {
            addr: addr.to_string(),
            options: Options {
                transport,
                frame,
                code,
                series,
                target,
                timeout: Duration::from_millis(g.timeout_ms.unwrap_or(3000).max(100)),
            },
        })
    }
}

/// A module I/O number as the manuals write it: `"03FF"`, `"0x03FF"`, or
/// 1023.
fn module_io(value: &serde_json::Value) -> Result<u16, String> {
    let bad = || format!("module_io {value} is two bytes, such as \"03FF\"");
    match value {
        serde_json::Value::Number(n) => n
            .as_u64()
            .and_then(|n| u16::try_from(n).ok())
            .ok_or_else(bad),
        serde_json::Value::String(text) => {
            let text = text.trim();
            let hex = text
                .strip_prefix("0x")
                .or_else(|| text.strip_prefix("0X"))
                .unwrap_or(text);
            u16::from_str_radix(hex, 16).map_err(|_| bad())
        }
        _ => Err(bad()),
    }
}
