//! A benchmark scenario, read from JSON.

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};

/// What the scenario measures.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// `connections` clients connect, optionally subscribe, and stay idle
    /// for the duration: connection density and connect latency.
    Idle,
    /// One publisher, `connections` subscribers to its address.
    Fanout,
    /// `connections` publishers, one subscriber to all of them.
    Fanin,
    /// `connections` clients in rooms of `room_size`; each publishes to its
    /// room and subscribes to it.
    Rooms,
    /// `connections` clients connect, then all drop and reconnect within
    /// `storm_spread_secs`, retrying with backoff like real clients.
    ReconnectStorm,
}

/// The signal the publishers send.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Signal {
    /// SET: the router keeps the latest value and may coalesce updates for
    /// a slow subscriber, so a gap is a coalesced update.
    Param,
    /// PUBLISH of an event: every one should arrive, so a gap is a loss.
    Event,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scenario {
    pub name: String,
    pub kind: Kind,
    /// `ws://` or `wss://` URL of the router.
    #[serde(default = "default_url")]
    pub url: String,
    /// Routers of one cluster to spread the connections over: connection
    /// `i` goes to `urls[i % n]`, and deliveries between connections on
    /// different routers are also reported apart. Empty: every connection
    /// goes to `url`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub urls: Vec<String>,
    /// Token sent in HELLO by every client.
    #[serde(default)]
    pub token: Option<String>,
    /// For `wss://`: accept any certificate (a self-signed one on a test
    /// machine).
    #[serde(default)]
    pub tls_accept_invalid_certs: bool,
    /// Clients: subscribers for fanout, publishers for fanin, all of them
    /// otherwise.
    pub connections: usize,
    #[serde(default = "default_room_size")]
    pub room_size: usize,
    /// Messages per second per publisher.
    #[serde(default = "default_rate")]
    pub rate: f64,
    #[serde(default = "default_signal")]
    pub signal: Signal,
    /// Padding bytes added to each message's value.
    #[serde(default)]
    pub payload_bytes: usize,
    /// Measured time, after the warmup.
    #[serde(default = "default_duration")]
    pub duration_secs: f64,
    /// Traffic before measuring starts.
    #[serde(default = "default_warmup")]
    pub warmup_secs: f64,
    /// Time after the last send for messages still in flight.
    #[serde(default = "default_drain")]
    pub drain_secs: f64,
    /// New connections opened per second while ramping up.
    #[serde(default = "default_connect_rate")]
    pub connect_rate: f64,
    /// Idle clients subscribe to an address of their own.
    #[serde(default = "default_true")]
    pub subscribe: bool,
    /// Share of subscribers that stop reading once connected (0 to 1).
    #[serde(default)]
    pub slow_fraction: f64,
    /// Local IP addresses to spread connections over, past the ephemeral
    /// port range of one address. Empty: the system chooses.
    #[serde(default)]
    pub local_addrs: Vec<String>,
    /// Prefix of every address the scenario uses.
    #[serde(default = "default_prefix")]
    pub address_prefix: String,
    /// Pid of a local router whose resident memory is sampled each second.
    #[serde(default)]
    pub relay_pid: Option<u32>,
    /// Longest wait for one connection's handshake.
    #[serde(default = "default_connect_timeout")]
    pub connect_timeout_secs: f64,
    /// Reconnect storm and rejoin: the window the reconnects are spread
    /// over (0: all at the same instant).
    #[serde(default)]
    pub storm_spread_secs: f64,
    /// Reconnect storm: further attempts after a failed reconnect, with
    /// exponential backoff from 100 ms.
    #[serde(default = "default_reconnect_retries")]
    pub reconnect_retries: u32,
    /// Ask for an ACK to every SET, as clients older than 5.0 do. Off: the
    /// HELLO lists `noack`, as 5.0 clients do.
    #[serde(default)]
    pub acks: bool,
    /// A connection the router closes reconnects (to the next router of
    /// `urls`, if there are several), with backoff from 100 ms, and
    /// carries on with its role. The time to get back in is reported.
    #[serde(default)]
    pub rejoin: bool,
    /// Every this many seconds, a JSON line with that interval's traffic,
    /// latency and open connections per router (0: none).
    #[serde(default)]
    pub report_every_secs: f64,
    /// Where those lines go (default: standard error).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intervals_path: Option<String>,
}

fn default_url() -> String {
    "ws://127.0.0.1:7330".to_string()
}
fn default_room_size() -> usize {
    50
}
fn default_rate() -> f64 {
    10.0
}
fn default_signal() -> Signal {
    Signal::Event
}
fn default_duration() -> f64 {
    30.0
}
fn default_warmup() -> f64 {
    5.0
}
fn default_drain() -> f64 {
    2.0
}
fn default_connect_rate() -> f64 {
    500.0
}
fn default_true() -> bool {
    true
}
fn default_prefix() -> String {
    "/bench".to_string()
}
fn default_connect_timeout() -> f64 {
    10.0
}
fn default_reconnect_retries() -> u32 {
    5
}

impl Scenario {
    pub fn check(&self) -> Result<()> {
        if self.connections == 0 {
            bail!("connections must be at least 1");
        }
        for url in self.router_urls() {
            if !(url.starts_with("ws://") || url.starts_with("wss://")) {
                bail!("url must be ws:// or wss://, got {url}");
            }
        }
        if self.report_every_secs < 0.0 {
            bail!("report_every_secs must not be negative");
        }
        if self.rate <= 0.0 && self.kind != Kind::Idle && self.kind != Kind::ReconnectStorm {
            bail!("rate must be positive");
        }
        if self.kind == Kind::Rooms && (self.room_size == 0 || self.room_size > self.connections) {
            bail!("room_size must be between 1 and connections");
        }
        if !(0.0..=1.0).contains(&self.slow_fraction) {
            bail!("slow_fraction must be between 0 and 1");
        }
        if self.connect_rate <= 0.0 {
            bail!("connect_rate must be positive");
        }
        if self.storm_spread_secs < 0.0 {
            bail!("storm_spread_secs must not be negative");
        }
        if !self.address_prefix.starts_with('/') {
            bail!("address_prefix must start with /");
        }
        Ok(())
    }

    /// The routers connections go to: `urls`, or `url` alone.
    pub fn router_urls(&self) -> Vec<&str> {
        if self.urls.is_empty() {
            vec![self.url.as_str()]
        } else {
            self.urls.iter().map(String::as_str).collect()
        }
    }

    /// Apply a `key=value` override, as JSON for the value (strings may be
    /// bare).
    pub fn set(&mut self, assignment: &str) -> Result<()> {
        let Some((key, raw)) = assignment.split_once('=') else {
            bail!("override must be key=value, got {assignment}");
        };
        let value: serde_json::Value = serde_json::from_str(raw)
            .unwrap_or_else(|_| serde_json::Value::String(raw.to_string()));
        let mut json = serde_json::to_value(&*self)?;
        let Some(map) = json.as_object_mut() else {
            bail!("scenario is not an object");
        };
        map.insert(key.to_string(), value);
        *self = serde_json::from_value(json)?;
        Ok(())
    }

    /// An example scenario of each kind, for `clasp-bench example`.
    pub fn example(kind: Kind) -> Self {
        let (connections, rate) = match kind {
            Kind::Idle | Kind::ReconnectStorm => (1000, 0.0),
            Kind::Fanout => (1000, 100.0),
            Kind::Fanin => (1000, 10.0),
            Kind::Rooms => (1000, 2.0),
        };
        Self {
            name: format!("{kind:?}").to_lowercase(),
            kind,
            url: default_url(),
            urls: Vec::new(),
            token: None,
            tls_accept_invalid_certs: false,
            connections,
            room_size: default_room_size(),
            rate,
            signal: default_signal(),
            payload_bytes: 0,
            duration_secs: default_duration(),
            warmup_secs: default_warmup(),
            drain_secs: default_drain(),
            connect_rate: default_connect_rate(),
            subscribe: true,
            slow_fraction: 0.0,
            local_addrs: Vec::new(),
            address_prefix: default_prefix(),
            relay_pid: None,
            connect_timeout_secs: default_connect_timeout(),
            storm_spread_secs: if kind == Kind::ReconnectStorm {
                1.0
            } else {
                0.0
            },
            reconnect_retries: default_reconnect_retries(),
            acks: false,
            rejoin: false,
            report_every_secs: 0.0,
            intervals_path: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_minimal_scenario_takes_the_defaults() {
        let s: Scenario =
            serde_json::from_str(r#"{"name":"x","kind":"fanout","connections":10}"#).unwrap();
        assert_eq!(s.signal, Signal::Event);
        assert_eq!(s.url, "ws://127.0.0.1:7330");
        s.check().unwrap();
    }

    #[test]
    fn overrides_take_json_or_bare_strings() {
        let mut s = Scenario::example(Kind::Fanout);
        s.set("connections=5").unwrap();
        s.set("url=wss://example.test/ws").unwrap();
        s.set("signal=\"param\"").unwrap();
        assert_eq!(s.connections, 5);
        assert_eq!(s.url, "wss://example.test/ws");
        assert_eq!(s.signal, Signal::Param);
        assert!(s.set("nope=1").is_err());
        s.set(r#"urls=["ws://a:1","ws://b:2"]"#).unwrap();
        assert_eq!(s.router_urls(), vec!["ws://a:1", "ws://b:2"]);
        s.set(r#"urls=["http://a"]"#).unwrap();
        assert!(s.check().is_err());
    }

    #[test]
    fn unknown_fields_and_bad_values_are_refused() {
        assert!(serde_json::from_str::<Scenario>(
            r#"{"name":"x","kind":"fanout","connections":10,"conections":5}"#
        )
        .is_err());
        let mut s = Scenario::example(Kind::Rooms);
        s.room_size = s.connections + 1;
        assert!(s.check().is_err());
    }
}
