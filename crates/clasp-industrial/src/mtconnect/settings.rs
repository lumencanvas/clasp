//! What an MTConnect gateway is told: the agent, how often to ask it
//! what changed, and which devices to bring in.

use serde::Deserialize;
use std::time::Duration;

/// The options an MTConnect gateway takes.
pub const OPTIONS: &[&str] = &[
    "namespace",
    "interval_ms",
    "timeout_ms",
    "count",
    "devices",
    "agent",
    "paths",
    "stream",
    "writes",
];

/// A gateway's settings.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// The agent's URL.
    pub url: String,
    pub namespace: String,
    pub interval: Duration,
    pub timeout: Duration,
    /// The most observations one sample request asks for.
    pub count: u32,
    /// The devices brought in, by name; all when empty.
    pub devices: Vec<String>,
    /// Bring in the agent's own device too.
    pub agent: bool,
    /// Put each data item under its components' names.
    pub paths: bool,
    /// Have the agent send what changed as it changes, at most every
    /// interval, instead of being asked.
    pub stream: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Given {
    namespace: Option<String>,
    interval_ms: Option<u64>,
    timeout_ms: Option<u64>,
    count: Option<u32>,
    devices: Option<serde_json::Value>,
    agent: Option<bool>,
    paths: Option<bool>,
    stream: Option<bool>,
    writes: Option<bool>,
}

impl Settings {
    /// The settings for the agent at `addr`: a URL, or `host:port`
    /// (port 5000 unless given).
    pub fn from_options(addr: &str, options: &serde_json::Value) -> Result<Settings, String> {
        let given = match options {
            serde_json::Value::Null => serde_json::Value::Object(Default::default()),
            other => other.clone(),
        };
        let g: Given = serde_json::from_value(given).map_err(|e| format!("options: {e}"))?;
        let addr = addr.trim().trim_end_matches('/');
        if addr.is_empty() {
            return Err("give the agent's address, such as http://10.0.0.20:5000".into());
        }
        let url = if addr.contains("://") {
            addr.to_string()
        } else {
            let (host, rest) = addr.split_once('/').unwrap_or((addr, ""));
            let host = if host.contains(':') {
                host.to_string()
            } else {
                format!("{host}:5000")
            };
            if rest.is_empty() {
                format!("http://{host}")
            } else {
                format!("http://{host}/{rest}")
            }
        };
        if !url.starts_with("http://") && !url.starts_with("https://") {
            return Err(format!(
                "{url}: an agent is reached over http:// or https://"
            ));
        }
        let namespace = g.namespace.unwrap_or_else(|| "/mtconnect".into());
        if !namespace.starts_with('/') || namespace.len() < 2 || namespace.contains(['*', '#']) {
            return Err(format!(
                "namespace {namespace:?} is an address such as /mtconnect"
            ));
        }
        let devices = match g.devices {
            None | Some(serde_json::Value::Null) => vec![],
            Some(serde_json::Value::String(s)) => vec![s],
            Some(serde_json::Value::Array(list)) => list
                .iter()
                .map(|d| d.as_str().map(str::to_string))
                .collect::<Option<Vec<_>>>()
                .ok_or("devices is a device's name or a list of them")?,
            Some(other) => return Err(format!("devices is a name or a list, not {other}")),
        };
        if g.writes == Some(true) {
            return Err("MTConnect is read only: an agent takes no writes".into());
        }
        let interval = g.interval_ms.unwrap_or(1000);
        if interval < 100 {
            return Err("interval_ms is 100 or more".into());
        }
        Ok(Settings {
            url,
            namespace: namespace.trim_end_matches('/').to_string(),
            interval: Duration::from_millis(interval),
            timeout: Duration::from_millis(g.timeout_ms.unwrap_or(5000).max(100)),
            count: g.count.unwrap_or(mtconnect::COUNT).clamp(1, 100_000),
            devices,
            agent: g.agent.unwrap_or(false),
            paths: g.paths.unwrap_or(false),
            stream: g.stream.unwrap_or(false),
        })
    }

    /// The agent as the status says it.
    pub fn target(&self) -> String {
        format!("mtconnect {}", self.url)
    }
}
