//! Z-Wave JS UI: the Z-Wave nodes its MQTT gateway puts on the broker.
//!
//! The nodes, and what each value is (its type, unit, range, choices,
//! whether it takes writes), come from the gateway's MQTT API
//! (`getNodes`), asked on each connection and when the gateway starts.
//! Values then come on their topics, ValueID or named, in any payload the
//! gateway sends: each a point at
//! `<namespace>/[<location>/]<node>/<class>/[endpoint_<n>/]<property>[/<key>]`.
//! A value Z-Wave JS calls stateless (a scene button's press) is an event.
//! A node Z-Wave JS calls dead is offline, and every node is when the
//! gateway is.
//!
//! A write goes through the API's `writeValue`, whose answer says whether
//! the node took it.
//!
//! The gateway's name (its MQTT settings' Name) is learned from its topics,
//! or tried as `zwave-js-ui` and `zwavejs2mqtt`; `gateway_name` says it.

use clasp_core::Value;
use serde_json::{json, Value as Json};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use super::json::{parse, text};
use super::settings::{self, Settings};
use super::{Confirm, Happening, Out, Profile, Write};

mod nodes;
mod topics;

use nodes::{read_nodes, read_value, Node};
use topics::{node_names, Topics};

/// The options a Z-Wave JS UI gateway takes.
pub const OPTIONS: &[&str] = &[
    "namespace",
    "writes",
    "username",
    "password",
    "client_id",
    "keep_alive",
    "tls_ca",
    "prefix",
    "gateway_name",
];

/// The names a gateway has unless renamed, newest first.
const DEFAULT_NAMES: &[&str] = &["zwave-js-ui", "zwavejs2mqtt"];
/// How long to listen for the gateway's name before trying the defaults.
const NAME_WAIT: Duration = Duration::from_secs(3);
/// How long `getNodes` has to answer before it is asked again.
const ASK_AGAIN: Duration = Duration::from_secs(15);
/// The least time between two asks for the nodes on a value not known.
const RELIST_GAP: Duration = Duration::from_secs(30);

/// The Z-Wave JS UI profile.
#[derive(Clone, Debug)]
pub struct ZwaveJsUi {
    prefix: String,
    /// The gateway's MQTT name, given or learned.
    gateway: Option<String>,
    given: bool,
    nodes: HashMap<u64, Node>,
    topics: Topics,
    listed: bool,
    connected_at: Option<Instant>,
    asked_at: Option<Instant>,
    tried_defaults: bool,
    /// Topics that matched no value, so a new one asks for the nodes again.
    unmatched: HashSet<String>,
    next_token: u64,
}

impl ZwaveJsUi {
    /// The settings and profile of the gateway `id` on the broker at `addr`.
    pub fn from_options(
        id: &str,
        addr: &str,
        options: &Json,
    ) -> Result<(Settings, ZwaveJsUi), String> {
        let (settings, o) = settings::read("zwave-js-ui", id, addr, options, OPTIONS, "/zwave")?;
        let prefix = settings::topic_part("prefix", o.text("prefix")?, "zwave")?;
        let gateway = match o.text("gateway_name")? {
            None => None,
            Some(name) => Some(settings::topic_part("gateway_name", Some(name), "")?),
        };
        Ok((
            settings,
            ZwaveJsUi {
                prefix,
                given: gateway.is_some(),
                gateway,
                nodes: HashMap::new(),
                topics: Topics::default(),
                listed: false,
                connected_at: None,
                asked_at: None,
                tried_defaults: false,
                unmatched: HashSet::new(),
                next_token: 1,
            },
        ))
    }

    fn api(&self, gateway: &str, call: &str) -> String {
        format!(
            "{}/_CLIENTS/ZWAVE_GATEWAY-{gateway}/api/{call}/set",
            self.prefix
        )
    }

    /// Ask the gateway, or each it may be, for its nodes.
    fn ask_nodes(&mut self, now: Instant) -> Vec<Happening> {
        self.asked_at = Some(now);
        let names: Vec<String> = match &self.gateway {
            Some(name) => vec![name.clone()],
            None => DEFAULT_NAMES.iter().map(|n| n.to_string()).collect(),
        };
        names
            .iter()
            .map(|name| {
                Happening::Send(Out::json(self.api(name, "getNodes"), &json!({"args": []})))
            })
            .collect()
    }

    /// The gateway's own topics: its status and the API's answers.
    fn client(&mut self, rest: &str, payload: &[u8], now: Instant) -> Vec<Happening> {
        let Some((client, what)) = rest.split_once('/') else {
            return Vec::new();
        };
        let Some(name) = client.strip_prefix("ZWAVE_GATEWAY-") else {
            return Vec::new();
        };
        let mut said = Vec::new();
        match &self.gateway {
            Some(known) if known != name => return Vec::new(),
            Some(_) => {}
            None => {
                self.gateway = Some(name.to_string());
                if !self.listed {
                    said.extend(self.ask_nodes(now));
                }
            }
        }
        let json = parse(payload).unwrap_or(Json::Null);
        match what {
            "status" => {
                let running = json.get("value").and_then(Json::as_bool).unwrap_or(false);
                said.push(Happening::Source(running));
                if running && self.listed {
                    // It may have restarted with other nodes.
                    said.extend(self.ask_nodes(now));
                }
            }
            "api/getNodes" => said.extend(self.listing(&json)),
            "api/writeValue" => {
                if let Some(token) = json
                    .get("origin")
                    .and_then(|o| o.get("clasp"))
                    .and_then(Json::as_u64)
                {
                    said.push(Happening::Answer(token, outcome(&json)));
                }
            }
            _ => {}
        }
        said
    }

    fn listing(&mut self, answer: &Json) -> Vec<Happening> {
        if answer.get("success").and_then(Json::as_bool) != Some(true) {
            let why = text(answer, "message").unwrap_or("no reason given");
            return vec![Happening::Hint(Some(format!(
                "Z-Wave JS UI did not list its nodes: {why}"
            )))];
        }
        let list = read_nodes(answer.get("result").unwrap_or(&Json::Null));
        self.listed = true;
        self.nodes = list.into_iter().map(|n| (n.id, n)).collect();
        self.topics = Topics::new(self.nodes.values());
        let mut said = vec![
            Happening::Hint(None),
            Happening::Devices(self.nodes.values().map(Node::spec).collect()),
        ];
        let mut ids: Vec<&u64> = self.nodes.keys().collect();
        ids.sort();
        for id in ids {
            let node = &self.nodes[id];
            let key = id.to_string();
            said.push(Happening::Online(key.clone(), !node.dead));
            let values = node
                .values
                .values()
                .filter(|v| v.spec().readable && !v.spec().event)
                .filter_map(|v| Some((v.key.clone(), Ok(v.read(v.value.as_ref()?)))))
                .collect();
            said.push(Happening::Values(key, values));
        }
        said
    }

    /// A value's topic.
    fn value(&mut self, rest: &str, payload: &[u8], now: Instant) -> Vec<Happening> {
        let json = parse(payload).unwrap_or_else(|_| {
            // A bare value: text, or what the gateway sent unquoted.
            Json::String(String::from_utf8_lossy(payload).into_owned())
        });
        // A gateway sending whole value ids says which value it is.
        if let Some(val) = json
            .get("nodeId")
            .and_then(Json::as_u64)
            .and(read_value(&json))
        {
            let node_id = json["nodeId"].as_u64().unwrap_or(0);
            return self.whole(node_id, val);
        }
        let Some((node_id, key)) = self.topics.value(rest) else {
            return self.unknown(rest, now);
        };
        let Some(val) = self.nodes.get(&node_id).and_then(|n| n.values.get(&key)) else {
            return Vec::new();
        };
        let raw = match &json {
            Json::Object(map) if map.contains_key("time") || map.contains_key("value") => {
                match map.get("value") {
                    // A stateless value's reset: no value.
                    None | Some(Json::Null) => return Vec::new(),
                    Some(v) => v.clone(),
                }
            }
            other => other.clone(),
        };
        let value = val.read(&raw);
        let spec = val.spec();
        let device = node_id.to_string();
        if spec.event {
            return vec![Happening::Event(device, key, value)];
        }
        vec![Happening::Values(device, vec![(key, Ok(value))])]
    }

    /// A value sent as a whole value id: described when new.
    fn whole(&mut self, node_id: u64, val: nodes::Val) -> Vec<Happening> {
        let mut said = Vec::new();
        let node = self.nodes.entry(node_id).or_insert_with(|| Node {
            id: node_id,
            name: String::new(),
            loc: String::new(),
            dead: false,
            values: Default::default(),
        });
        let raw = val.value.clone();
        let changed = node.values.get(&val.key).map(|v| v.spec()) != Some(val.spec());
        let key = val.key.clone();
        node.values.insert(key.clone(), val);
        if changed {
            let names = node_names(node);
            let val = &node.values[&key];
            self.topics.add_value(node, &names, val);
            said.push(Happening::Device(node.spec()));
        }
        let val = &self.nodes[&node_id].values[&key];
        if let Some(raw) = raw {
            let value = val.read(&raw);
            let device = node_id.to_string();
            said.push(if val.spec().event {
                Happening::Event(device, key, value)
            } else {
                Happening::Values(device, vec![(key, Ok(value))])
            });
        }
        said
    }

    /// A topic that is no value known: a node's other topics, or a value
    /// the node list did not have yet, which asks for the list again.
    fn unknown(&mut self, rest: &str, now: Instant) -> Vec<Happening> {
        if !self.listed || rest.ends_with("/lastActive") || rest.ends_with("/nodeinfo") {
            return Vec::new();
        }
        let due = self
            .asked_at
            .is_none_or(|at| now.duration_since(at) >= RELIST_GAP);
        if due && self.unmatched.insert(rest.to_string()) {
            return self.ask_nodes(now);
        }
        Vec::new()
    }

    /// A node's status: dead is offline; asleep is not.
    fn status(&self, rest: &str, payload: &[u8]) -> Vec<Happening> {
        let segments: Vec<&str> = rest.split('/').collect();
        let Some(id) = self.topics.node(&segments) else {
            return Vec::new();
        };
        let Ok(json) = parse(payload) else {
            return Vec::new();
        };
        let online = match json.get("status").and_then(Json::as_str) {
            Some("Dead") => false,
            Some(_) => true,
            // A bare false is a node asleep as much as dead.
            None => match json
                .as_bool()
                .or_else(|| json.get("value").and_then(Json::as_bool))
            {
                Some(true) => true,
                _ => return Vec::new(),
            },
        };
        vec![Happening::Online(id.to_string(), online)]
    }
}

/// What a `writeValue` answer says: the call, then the node's result.
fn outcome(answer: &Json) -> Result<(), String> {
    if answer.get("success").and_then(Json::as_bool) != Some(true) {
        let why = text(answer, "message").unwrap_or("the call failed");
        return Err(format!("Z-Wave JS UI refused the write: {why}"));
    }
    let result = answer.get("result").unwrap_or(&Json::Null);
    if let Some(ok) = result.as_bool() {
        return if ok {
            Ok(())
        } else {
            Err("the node did not take the write".into())
        };
    }
    let Some(status) = result.get("status").and_then(Json::as_u64) else {
        return Ok(());
    };
    let why = match status {
        // Working on it, done unsupervised, done.
        0x01 | 0xfe | 0xff => return Ok(()),
        0x00 => "the node does not support it",
        0x02 => "the node refused it",
        0x03 => "the node has no such endpoint",
        0x04 => "Z-Wave JS cannot write this value",
        0x05 => "the value is not valid for the node",
        _ => "the node did not take it",
    };
    let said = text(result, "message")
        .map(|m| format!(" ({m})"))
        .unwrap_or_default();
    Err(format!("{why}{said}"))
}

impl Profile for ZwaveJsUi {
    fn source(&self) -> &'static str {
        "Z-Wave JS UI"
    }

    fn connected(&mut self, now: Instant) -> Vec<Happening> {
        self.listed = false;
        self.connected_at = Some(now);
        self.asked_at = None;
        self.tried_defaults = false;
        if !self.given {
            self.gateway = None;
        }
        let mut said = vec![Happening::Send(Out::Subscribe(vec![format!(
            "{}/#",
            self.prefix
        )]))];
        if self.gateway.is_some() {
            said.extend(self.ask_nodes(now));
        }
        said
    }

    fn message(&mut self, topic: &str, payload: &[u8], now: Instant) -> Vec<Happening> {
        let Some(rest) = topic
            .strip_prefix(self.prefix.as_str())
            .and_then(|t| t.strip_prefix('/'))
        else {
            return Vec::new();
        };
        if let Some(client) = rest.strip_prefix("_CLIENTS/") {
            return self.client(client, payload, now);
        }
        if rest.starts_with("_EVENTS_/") || rest.ends_with("/set") {
            return Vec::new();
        }
        // A value can be called status too: values first.
        if rest.ends_with("/status") && self.topics.value(rest).is_none() {
            return self.status(rest, payload);
        }
        self.value(rest, payload, now)
    }

    fn tick(&mut self, now: Instant) -> Vec<Happening> {
        let Some(connected) = self.connected_at else {
            return Vec::new();
        };
        if self.listed {
            return Vec::new();
        }
        let mut said = Vec::new();
        if self.gateway.is_none()
            && !self.tried_defaults
            && now.duration_since(connected) >= NAME_WAIT
        {
            self.tried_defaults = true;
            said.extend(self.ask_nodes(now));
        } else if self
            .asked_at
            .is_some_and(|at| now.duration_since(at) >= ASK_AGAIN)
        {
            said.extend(self.ask_nodes(now));
            said.push(Happening::Hint(Some(match &self.gateway {
                Some(name) => format!(
                    "no answer from Z-Wave JS UI's gateway {name} on {}/_CLIENTS: is it running?",
                    self.prefix
                ),
                None => format!(
                    "no word from Z-Wave JS UI under {}/: set gateway_name to the Name in \
                     its MQTT settings, and prefix to its Prefix",
                    self.prefix
                ),
            })));
        }
        said
    }

    fn write(&mut self, device: &str, key: &str, value: &Value) -> Result<Write, String> {
        let gateway = self
            .gateway
            .clone()
            .ok_or("Z-Wave JS UI's gateway has not been heard from yet")?;
        let node: u64 = device.parse().map_err(|_| "not a Z-Wave node")?;
        let val = self
            .nodes
            .get(&node)
            .and_then(|n| n.values.get(key))
            .ok_or("Z-Wave JS UI no longer lists the value")?;
        let encoded = val.encode(value)?;
        let token = self.next_token;
        self.next_token += 1;
        let body = json!({"args": [val.id(node), encoded], "clasp": token});
        Ok(Write {
            out: vec![Out::json(self.api(&gateway, "writeValue"), &body)],
            confirm: Confirm::Answer(token),
        })
    }
}

#[cfg(test)]
mod tests;
