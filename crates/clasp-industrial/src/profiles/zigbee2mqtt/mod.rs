//! Zigbee2MQTT: the Zigbee devices and groups it puts on the broker.
//!
//! The devices and what each one exposes come from the retained
//! `<base>/bridge/devices`, so the points have their types, units and
//! ranges before a value arrives. Each device's state (`<base>/<name>`) is
//! one JSON object: each property a point at `<namespace>/<name>/<property>`.
//! A button's `action` is an event. `<base>/<name>/availability` says when
//! a device is offline, and `<base>/bridge/state` when Zigbee2MQTT is.
//!
//! A write goes to `<base>/<name>/set` as `{"<property>": value}`, a
//! binary property's `true` and `false` as the device's own `ON` and `OFF`.
//!
//! Zigbee2MQTT keeps no state on the broker unless told to, so once the
//! devices are known the gateway asks each mains powered one it has heard
//! nothing from for its gettable properties (`<base>/<name>/get`), a few a
//! second. `read_on_start: false` turns that off.

use clasp_core::Value;
use serde_json::{json, Value as Json};
use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use super::json::{parse, text, to_value};
use super::settings::{self, Settings};
use super::{Confirm, DeviceSpec, Happening, Out, Profile, Spec, Write};

mod exposes;

use exposes::{is_event, Expose, GETTABLE};

/// The options a Zigbee2MQTT gateway takes.
pub const OPTIONS: &[&str] = &[
    "namespace",
    "writes",
    "username",
    "password",
    "client_id",
    "keep_alive",
    "tls_ca",
    "base_topic",
    "read_on_start",
];

/// How long retained states have to arrive before devices are asked.
const SETTLE: Duration = Duration::from_secs(3);
/// The gap between two devices asked for their state.
const ASK_GAP: Duration = Duration::from_millis(250);
/// How long to wait for the device list before the status says so.
const LIST_WAIT: Duration = Duration::from_secs(10);

/// The Zigbee2MQTT profile.
#[derive(Clone, Debug)]
pub struct Zigbee2Mqtt {
    base: String,
    read_on_start: bool,
    /// Devices and groups by friendly name.
    named: HashMap<String, Dev>,
    /// Friendly names by device key.
    names: HashMap<String, String>,
    /// The last device and group lists.
    devices_json: Option<Json>,
    groups_json: Option<Json>,
    listed: bool,
    connected_at: Option<Instant>,
    /// Devices to ask for their state, and when the next may be.
    asks: VecDeque<String>,
    asked: bool,
    next_ask: Option<Instant>,
}

/// A device or group, as the lists say it.
#[derive(Clone, Debug)]
struct Dev {
    key: String,
    exposes: HashMap<String, Expose>,
    mains: bool,
    heard: bool,
}

impl Zigbee2Mqtt {
    /// The settings and profile of the gateway `id` on the broker at `addr`.
    pub fn from_options(
        id: &str,
        addr: &str,
        options: &Json,
    ) -> Result<(Settings, Zigbee2Mqtt), String> {
        let (settings, o) = settings::read("zigbee2mqtt", id, addr, options, OPTIONS, "/zigbee")?;
        let base = settings::topic_part("base_topic", o.text("base_topic")?, "zigbee2mqtt")?;
        let profile = Zigbee2Mqtt {
            base,
            read_on_start: o.flag("read_on_start", true)?,
            named: HashMap::new(),
            names: HashMap::new(),
            devices_json: None,
            groups_json: None,
            listed: false,
            connected_at: None,
            asks: VecDeque::new(),
            asked: false,
            next_ask: None,
        };
        Ok((settings, profile))
    }

    /// The device list (and groups) as the gateway's devices.
    fn describe(&mut self, now: Instant) -> Vec<Happening> {
        let Some(devices) = self.devices_json.as_ref().and_then(Json::as_array) else {
            return Vec::new();
        };
        let mut named = HashMap::new();
        let mut by_ieee: HashMap<String, Vec<Expose>> = HashMap::new();
        let mut specs = Vec::new();
        for device in devices {
            if text(device, "type") == Some("Coordinator")
                || device.get("disabled").and_then(Json::as_bool) == Some(true)
            {
                continue;
            }
            let (Some(key), Some(name)) =
                (text(device, "ieee_address"), text(device, "friendly_name"))
            else {
                continue;
            };
            let list = device
                .get("definition")
                .and_then(|d| d.get("exposes"))
                .map(exposes::read)
                .unwrap_or_default();
            let mains = text(device, "power_source")
                .is_some_and(|p| p.starts_with("Mains") || p.starts_with("DC"));
            specs.push(DeviceSpec {
                key: key.to_string(),
                name: name.to_string(),
                points: list.iter().map(Expose::spec).collect(),
            });
            by_ieee.insert(key.to_string(), list.clone());
            let heard = self.named.get(name).is_some_and(|d| d.heard);
            named.insert(
                name.to_string(),
                Dev {
                    key: key.to_string(),
                    exposes: list.into_iter().map(|e| (e.property.clone(), e)).collect(),
                    mains,
                    heard,
                },
            );
        }
        for group in self
            .groups_json
            .as_ref()
            .and_then(Json::as_array)
            .into_iter()
            .flatten()
        {
            let (Some(id), Some(name)) = (
                group.get("id").and_then(Json::as_u64),
                text(group, "friendly_name"),
            ) else {
                continue;
            };
            let members: Vec<&Vec<Expose>> = group
                .get("members")
                .and_then(Json::as_array)
                .into_iter()
                .flatten()
                .filter_map(|m| text(m, "ieee_address"))
                .filter_map(|ieee| by_ieee.get(ieee))
                .collect();
            let shared = shared_exposes(&members);
            let key = format!("group:{id}");
            specs.push(DeviceSpec {
                key: key.clone(),
                name: name.to_string(),
                points: shared.iter().map(Expose::spec).collect(),
            });
            let heard = self.named.get(name).is_some_and(|d| d.heard);
            named.insert(
                name.to_string(),
                Dev {
                    key,
                    exposes: shared
                        .into_iter()
                        .map(|e| (e.property.clone(), e))
                        .collect(),
                    mains: false,
                    heard,
                },
            );
        }
        self.names = named
            .iter()
            .map(|(n, d)| (d.key.clone(), n.clone()))
            .collect();
        self.named = named;
        let mut said = Vec::new();
        if !self.listed {
            self.listed = true;
            // Now the names are known, every state can be read.
            said.push(Happening::Send(Out::Subscribe(vec![format!(
                "{}/#",
                self.base
            )])));
            said.push(Happening::Hint(None));
            if self.read_on_start {
                self.next_ask = Some(now + SETTLE);
            }
        }
        said.push(Happening::Devices(specs));
        said
    }

    fn bridge(&mut self, what: &str, payload: &[u8], now: Instant) -> Vec<Happening> {
        match what {
            "state" => {
                let state = match parse(payload) {
                    Ok(json) => text(&json, "state").map(str::to_string),
                    Err(_) => std::str::from_utf8(payload)
                        .ok()
                        .map(|s| s.trim().to_string()),
                };
                match state.as_deref() {
                    Some("online") => vec![Happening::Source(true)],
                    Some("offline") => vec![Happening::Source(false)],
                    _ => Vec::new(),
                }
            }
            "devices" => match parse(payload) {
                Ok(json) if json.is_array() => {
                    self.devices_json = Some(json);
                    self.describe(now)
                }
                _ => Vec::new(),
            },
            "groups" => match parse(payload) {
                Ok(json) if json.is_array() => {
                    self.groups_json = Some(json);
                    self.describe(now)
                }
                _ => Vec::new(),
            },
            _ => Vec::new(),
        }
    }

    /// A device's state message.
    fn state(&mut self, name: &str, payload: &[u8]) -> Vec<Happening> {
        let Some(dev) = self.named.get_mut(name) else {
            return Vec::new();
        };
        let Ok(Json::Object(state)) = parse(payload) else {
            return Vec::new();
        };
        dev.heard = true;
        let mut values = Vec::new();
        let mut said = Vec::new();
        for (property, json) in &state {
            if is_event(property) {
                // An empty action clears a sensor in some setups: no press.
                if let Some(action) = json.as_str().filter(|a| !a.is_empty()) {
                    let value = Value::String(action.to_string());
                    said.push(Happening::Event(dev.key.clone(), property.clone(), value));
                }
                continue;
            }
            let got = match dev.exposes.get(property) {
                Some(expose) => expose.value(json),
                None => Ok(to_value(json)),
            };
            values.push((property.clone(), got));
        }
        said.insert(0, Happening::Values(dev.key.clone(), values));
        said
    }

    fn ask_next(&mut self, now: Instant) -> Vec<Happening> {
        let Some(at) = self.next_ask else {
            return Vec::new();
        };
        if now < at {
            return Vec::new();
        }
        if !std::mem::replace(&mut self.asked, true) {
            // The first time: everyone not heard from yet.
            let mut names: Vec<&String> = self
                .named
                .iter()
                .filter(|(_, d)| d.mains && !d.heard)
                .map(|(n, _)| n)
                .collect();
            names.sort();
            self.asks = names.into_iter().cloned().collect();
        }
        while let Some(name) = self.asks.pop_front() {
            let Some(dev) = self.named.get(&name).filter(|d| !d.heard) else {
                continue;
            };
            let mut gets: Vec<&String> = dev
                .exposes
                .values()
                .filter(|e| e.access & GETTABLE != 0 && !is_event(&e.property))
                .map(|e| &e.property)
                .collect();
            if gets.is_empty() {
                continue;
            }
            gets.sort();
            let body: serde_json::Map<String, Json> =
                gets.into_iter().map(|p| (p.clone(), json!(""))).collect();
            self.next_ask = Some(now + ASK_GAP);
            let topic = format!("{}/{name}/get", self.base);
            return vec![Happening::Send(Out::json(topic, &Json::Object(body)))];
        }
        self.next_ask = None;
        Vec::new()
    }
}

/// What every member of a group exposes and takes writes of.
fn shared_exposes(members: &[&Vec<Expose>]) -> Vec<Expose> {
    let Some((first, rest)) = members.split_first() else {
        return Vec::new();
    };
    first
        .iter()
        .filter(|e| e.spec().writable && !is_event(&e.property))
        .filter(|e| {
            let same = |o: &Expose| {
                o.property == e.property
                    && std::mem::discriminant(&o.kind) == std::mem::discriminant(&e.kind)
            };
            rest.iter().all(|m| m.iter().any(same))
        })
        .cloned()
        .collect()
}

impl Profile for Zigbee2Mqtt {
    fn source(&self) -> &'static str {
        "Zigbee2MQTT"
    }

    fn connected(&mut self, now: Instant) -> Vec<Happening> {
        self.listed = false;
        self.connected_at = Some(now);
        self.asks.clear();
        self.asked = false;
        self.next_ask = None;
        let bridge = |what: &str| format!("{}/bridge/{what}", self.base);
        // The lists first, so each state message's device is known.
        vec![Happening::Send(Out::Subscribe(vec![
            bridge("state"),
            bridge("devices"),
            bridge("groups"),
        ]))]
    }

    fn message(&mut self, topic: &str, payload: &[u8], now: Instant) -> Vec<Happening> {
        let Some(rest) = topic
            .strip_prefix(self.base.as_str())
            .and_then(|t| t.strip_prefix('/'))
        else {
            return Vec::new();
        };
        if let Some(what) = rest.strip_prefix("bridge/") {
            return self.bridge(what, payload, now);
        }
        if self.named.contains_key(rest) {
            return self.state(rest, payload);
        }
        if let Some(name) = rest.strip_suffix("/availability") {
            if let Some(dev) = self.named.get(name) {
                let state = match parse(payload) {
                    Ok(json) => text(&json, "state").map(str::to_string),
                    Err(_) => std::str::from_utf8(payload)
                        .ok()
                        .map(|s| s.trim().to_string()),
                };
                return match state.as_deref() {
                    Some("online") => vec![Happening::Online(dev.key.clone(), true)],
                    Some("offline") => vec![Happening::Online(dev.key.clone(), false)],
                    _ => Vec::new(),
                };
            }
        }
        // `/set` and `/get` (ours included), and attribute topics.
        Vec::new()
    }

    fn tick(&mut self, now: Instant) -> Vec<Happening> {
        let mut said = Vec::new();
        if !self.listed
            && self
                .connected_at
                .is_some_and(|at| now.duration_since(at) >= LIST_WAIT)
        {
            said.push(Happening::Hint(Some(format!(
                "no device list from Zigbee2MQTT on {}/bridge/devices yet: is it running, \
                 and is base_topic right?",
                self.base
            ))));
        }
        said.extend(self.ask_next(now));
        said
    }

    fn write(&mut self, device: &str, key: &str, value: &Value) -> Result<Write, String> {
        let name = self
            .names
            .get(device)
            .ok_or("Zigbee2MQTT no longer lists the device")?;
        let expose = self.named.get(name).and_then(|d| d.exposes.get(key));
        let Some(expose) = expose else {
            return Err("Zigbee2MQTT does not say the point is settable".into());
        };
        let encoded = expose.encode(value)?;
        let spec: Spec = expose.spec();
        let mut body = serde_json::Map::new();
        body.insert(key.to_string(), encoded);
        Ok(Write {
            out: vec![Out::json(
                format!("{}/{name}/set", self.base),
                &Json::Object(body),
            )],
            confirm: if spec.readable {
                Confirm::Value
            } else {
                Confirm::Queued
            },
        })
    }
}

#[cfg(test)]
mod tests;
