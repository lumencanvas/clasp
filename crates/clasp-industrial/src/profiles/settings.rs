//! What every profile's gateway is told: the broker, the namespace, and
//! whether writes go out.

use serde_json::Value as Json;
use std::time::Duration;

use crate::mqtt::{names, Connection, Options};

/// The options every profile takes.
#[cfg(test)]
pub const COMMON: &[&str] = &[
    "namespace",
    "writes",
    "username",
    "password",
    "client_id",
    "keep_alive",
    "tls_ca",
];

/// A profile gateway's settings.
#[derive(Clone, Debug)]
pub struct Settings {
    /// The protocol, as hosts name it.
    pub protocol: &'static str,
    pub connection: Connection,
    pub namespace: String,
    pub writes: bool,
    /// How long a device may be silent before its points are uncertain.
    pub stale_after: Option<Duration>,
}

impl Settings {
    /// The broker's URL.
    pub fn broker_url(&self) -> String {
        self.connection.broker_url()
    }

    /// What the status says is talked to.
    pub fn target(&self) -> String {
        format!("{} {}", self.protocol, self.broker_url())
    }
}

/// The common settings of the gateway `id` on the broker at `addr`, and
/// the options for the profile to read its own from.
pub(crate) fn read(
    protocol: &'static str,
    id: &str,
    addr: &str,
    options: &Json,
    allowed: &[&str],
    namespace: &str,
) -> Result<(Settings, Options), String> {
    let o = Options::new(options, allowed)?;
    let own = names::segment(if id.is_empty() { protocol } else { id });
    let stale_after = match o.map.get("stale_minutes") {
        None | Some(Json::Null) => None,
        Some(n) => Some(
            n.as_f64()
                .filter(|m| *m >= 1.0 && *m <= 60.0 * 24.0 * 30.0)
                .map(|m| Duration::from_secs_f64(m * 60.0))
                .ok_or("stale_minutes must be 1 to 43200 minutes")?,
        ),
    };
    let settings = Settings {
        protocol,
        connection: o.connection(&own, addr)?,
        namespace: o.namespace(namespace)?,
        writes: o.flag("writes", false)?,
        stale_after,
    };
    Ok((settings, o))
}

/// A topic part from an option: no wildcards, no leading or trailing `/`.
pub(crate) fn topic_part(
    what: &str,
    given: Option<String>,
    default: &str,
) -> Result<String, String> {
    let part = given.unwrap_or_else(|| default.to_string());
    let part = part.trim_matches('/').to_string();
    if part.is_empty() || part.contains(['+', '#']) {
        return Err(format!(
            "{what} {part:?} must not be empty or hold '+' or '#'"
        ));
    }
    Ok(part)
}
