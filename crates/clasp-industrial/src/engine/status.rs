//! A device's status, published at `<namespace>/_status`: whether it is
//! connected, since when, why not, and how polling and writes are going.
//!
//! A change of state, error, bad points or writes is published at once;
//! the poll counters ride along, or every ten seconds while they change.

use clasp_core::Value;
use std::collections::HashMap;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub(crate) const STATS_EVERY: Duration = Duration::from_secs(10);

/// Where a bridge that serves the params under its namespace to others (an
/// OPC UA server, a Sparkplug edge node) says its own status:
/// `<namespace>/_<protocol>/<name>/_status`. The namespace it serves is
/// often a gateway's, whose `_status` it must not take the place of, and
/// two servers of one namespace (an open one and an encrypted one) must not
/// take each other's.
#[cfg(any(feature = "sparkplug", feature = "opcua-server"))]
pub(crate) fn served_status(namespace: &str, protocol: &str, name: &str) -> String {
    let mut own = String::new();
    for c in name.trim().chars() {
        if c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.') {
            own.push(c);
        } else if !own.ends_with('-') {
            own.push('-');
        }
    }
    let own: String = own.chars().take(64).collect();
    let own = if own.is_empty() { protocol } else { &own };
    format!("{namespace}/_{protocol}/{own}/_status")
}

/// What the last write was.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LastWrite {
    pub point: String,
    pub value: Value,
    pub ok: bool,
    pub why: Option<String>,
    pub at: u64,
}

#[derive(Clone, Debug)]
pub(crate) struct Status {
    pub state: &'static str,
    pub since: u64,
    pub error: Option<String>,
    pub target: String,
    pub points: usize,
    /// Points not read.
    pub bad: usize,
    /// Points whose value is published, but in doubt (OPC UA's uncertain,
    /// a BACnet object out of service or overridden).
    pub doubtful: Vec<String>,
    pub polls: u64,
    pub errors: u64,
    pub overruns: u64,
    pub poll_ms: u64,
    pub writes: u64,
    pub refused: u64,
    pub last_write: Option<LastWrite>,
    /// More a gateway says about itself (a Sparkplug host's nodes online).
    pub extra: Vec<(&'static str, Value)>,
    /// What a gateway counts (messages lost in transit), which rides along
    /// like the poll counters rather than going out at once.
    pub counters: Vec<(&'static str, Value)>,
    /// Whether it polls: one that is sent changes, or serves them, has no
    /// polls, overruns or poll time to say.
    polled: bool,
    sent: Option<(Value, Instant)>,
    sent_key: Option<Key>,
}

/// What, when it changes, is published at once.
#[derive(Clone, Debug, PartialEq)]
struct Key {
    state: &'static str,
    error: Option<String>,
    bad: usize,
    doubtful: Vec<String>,
    writes: u64,
    refused: u64,
    extra: Vec<(&'static str, Value)>,
}

pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

impl Status {
    pub fn new(target: String, points: usize) -> Status {
        Status {
            state: "connecting",
            since: now_ms(),
            error: None,
            target,
            points,
            bad: 0,
            doubtful: Vec::new(),
            polls: 0,
            errors: 0,
            overruns: 0,
            poll_ms: 0,
            writes: 0,
            refused: 0,
            last_write: None,
            extra: Vec::new(),
            counters: Vec::new(),
            polled: true,
            sent: None,
            sent_key: None,
        }
    }

    /// The status of a gateway that does not poll.
    #[cfg(any(
        test,
        feature = "sparkplug",
        feature = "opcua-server",
        feature = "mqtt-profiles",
        feature = "opcua-pubsub"
    ))]
    pub fn unpolled(target: String, points: usize) -> Status {
        Status {
            polled: false,
            ..Status::new(target, points)
        }
    }

    /// Move to `state`, with `error` saying why when it is not up.
    pub fn set(&mut self, state: &'static str, error: Option<String>) {
        if self.state != state {
            self.since = now_ms();
        }
        self.state = state;
        self.error = error;
    }

    pub fn wrote(&mut self, point: &str, value: &Value, refused: Option<String>) {
        if refused.is_some() {
            self.refused += 1;
        } else {
            self.writes += 1;
        }
        self.last_write = Some(LastWrite {
            point: point.to_string(),
            value: value.clone(),
            ok: refused.is_none(),
            why: refused,
            at: now_ms(),
        });
    }

    /// The value to publish now, if any.
    pub fn due(&mut self, now: Instant) -> Option<Value> {
        let key = Key {
            state: self.state,
            error: self.error.clone(),
            bad: self.bad,
            doubtful: self.doubtful.clone(),
            writes: self.writes,
            refused: self.refused,
            extra: self.extra.clone(),
        };
        let urgent = self.sent_key.as_ref() != Some(&key);
        let stale = self
            .sent
            .as_ref()
            .is_none_or(|(_, at)| now.duration_since(*at) >= STATS_EVERY);
        if !urgent && !stale {
            return None;
        }
        let value = self.value();
        if !urgent && self.sent.as_ref().is_some_and(|(v, _)| *v == value) {
            return None;
        }
        self.sent = Some((value.clone(), now));
        self.sent_key = Some(key);
        Some(value)
    }

    fn value(&self) -> Value {
        let text = |s: &str| Value::String(s.to_string());
        let mut map = HashMap::from([
            ("state".to_string(), text(self.state)),
            ("since".to_string(), Value::Int(self.since as i64)),
            (
                "error".to_string(),
                self.error.as_deref().map_or(Value::Null, text),
            ),
            ("target".to_string(), text(&self.target)),
            ("points".to_string(), Value::Int(self.points as i64)),
            ("bad".to_string(), Value::Int(self.bad as i64)),
            (
                "uncertain".to_string(),
                Value::Int(self.doubtful.len() as i64),
            ),
            ("errors".to_string(), Value::Int(self.errors as i64)),
            ("writes".to_string(), Value::Int(self.writes as i64)),
            ("refused".to_string(), Value::Int(self.refused as i64)),
        ]);
        if self.polled {
            map.insert("polls".to_string(), Value::Int(self.polls as i64));
            map.insert("overruns".to_string(), Value::Int(self.overruns as i64));
            map.insert("poll_ms".to_string(), Value::Int(self.poll_ms as i64));
        }
        if !self.doubtful.is_empty() {
            map.insert(
                "doubtful".to_string(),
                Value::Array(self.doubtful.iter().map(|n| text(n)).collect()),
            );
        }
        for (key, value) in self.extra.iter().chain(&self.counters) {
            map.insert(key.to_string(), value.clone());
        }
        if let Some(w) = &self.last_write {
            map.insert(
                "last_write".to_string(),
                Value::Map(HashMap::from([
                    ("point".to_string(), text(&w.point)),
                    ("value".to_string(), w.value.clone()),
                    ("ok".to_string(), Value::Bool(w.ok)),
                    (
                        "why".to_string(),
                        w.why.as_deref().map_or(Value::Null, text),
                    ),
                    ("at".to_string(), Value::Int(w.at as i64)),
                ])),
            );
        }
        Value::Map(map)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_go_out_at_once_and_counters_every_ten_seconds() {
        let mut status = Status::new("modbus 127.0.0.1:502".into(), 3);
        let t0 = Instant::now();
        assert!(status.due(t0).is_some());
        status.polls += 1;
        assert!(status.due(t0).is_none(), "counters wait");
        status.set("up", None);
        assert!(status.due(t0).is_some(), "a new state does not");
        status.polls += 1;
        assert!(status.due(t0 + STATS_EVERY).is_some());
        assert!(status.due(t0 + STATS_EVERY * 2).is_none(), "nothing new");
        status.wrote("speed", &Value::Int(3), Some("writes are off".into()));
        let Some(Value::Map(map)) = status.due(t0 + STATS_EVERY * 2) else {
            panic!("a refused write goes out at once");
        };
        assert_eq!(map["refused"], Value::Int(1));
        assert!(map.contains_key("polls"));
    }

    #[test]
    fn a_gateway_that_does_not_poll_says_nothing_of_polls() {
        let mut status = Status::unpolled("zigbee2mqtt mqtt://broker:1883".into(), 0);
        let Some(Value::Map(map)) = status.due(Instant::now()) else {
            panic!("the first status goes out");
        };
        for key in ["polls", "overruns", "poll_ms"] {
            assert!(!map.contains_key(key), "{key}");
        }
        assert_eq!(map["state"], Value::String("connecting".into()));
    }

    #[test]
    fn counters_ride_along_and_do_not_go_out_at_once() {
        let mut status = Status::unpolled("opcua-pubsub opc.udp://239.0.0.1:4840".into(), 0);
        let t0 = Instant::now();
        assert!(status.due(t0).is_some());
        status.counters = vec![("gaps", Value::Int(3))];
        assert!(status.due(t0).is_none(), "a count waits");
        let Some(Value::Map(map)) = status.due(t0 + STATS_EVERY) else {
            panic!("and goes out with the next");
        };
        assert_eq!(map["gaps"], Value::Int(3));
    }
}
