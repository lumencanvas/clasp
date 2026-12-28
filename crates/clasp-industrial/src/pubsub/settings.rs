//! What an OPC UA PubSub gateway is told: where the data sets come (a
//! UDP address or an MQTT broker), which publishers to take, and the
//! metadata of those that never send theirs.

use opcua_pubsub::{BuiltinType, DataSetMetaData, FieldMetaData};
use serde_json::Value as Json;
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, ToSocketAddrs};
use std::time::Duration;

use super::sets::Known;
use crate::mqtt::{names, Connection, Options};

/// The options a PubSub gateway takes.
pub const OPTIONS: &[&str] = &[
    "namespace",
    "interface",
    "topics",
    "publishers",
    "datasets",
    "discovery",
    "stale_ms",
    "browse_ms",
    "writes",
    "username",
    "password",
    "client_id",
    "keep_alive",
    "tls_ca",
];

/// The UDP port PubSub uses unless told.
pub const PORT: u16 = 4840;

/// Where the messages come.
#[derive(Clone, Debug)]
pub enum Transport {
    /// A UDP address: a multicast group to join, or one of this host's to
    /// bind (`0.0.0.0` for all), on a port.
    Udp {
        at: SocketAddr,
        /// The interface to join a group on, by its address.
        interface: Option<Ipv4Addr>,
    },
    /// An MQTT broker, and the topics to take.
    Mqtt {
        connection: Connection,
        topics: Vec<String>,
    },
}

/// A gateway's settings.
#[derive(Clone, Debug)]
pub struct Settings {
    pub transport: Transport,
    pub namespace: String,
    /// The publishers taken, by id as text; all when empty.
    pub publishers: Vec<String>,
    /// Metadata given for data sets whose publishers do not send theirs,
    /// by publisher and writer id.
    pub datasets: HashMap<(String, u16), Known>,
    /// Ask a UDP publisher for a data set's metadata it has not sent.
    pub discovery: bool,
    /// How long a data set may be silent before its fields are uncertain:
    /// `None` to judge by how often it comes, `Some(ZERO)` never.
    pub stale_after: Option<Duration>,
    /// How long `--browse` listens.
    pub browse_for: Duration,
}

impl Settings {
    /// The settings for messages at `addr`: `opc.udp://host:port` (or
    /// `host:port`, port 4840 unless given) for UDP, `mqtt://` or
    /// `mqtts://` for a broker.
    pub fn from_options(id: &str, addr: &str, options: &Json) -> Result<Settings, String> {
        let o = Options::new(options, OPTIONS)?;
        let addr = addr.trim().trim_end_matches('/');
        if addr.is_empty() {
            return Err(
                "give where the messages come, such as opc.udp://239.0.0.1:4840 or mqtt://broker"
                    .into(),
            );
        }
        let mqtt = ["mqtt://", "mqtts://", "tcp://", "ssl://"]
            .iter()
            .any(|s| addr.starts_with(s));
        let transport = if mqtt {
            for udp_only in ["interface", "discovery"] {
                if o.map.contains_key(udp_only) {
                    return Err(format!("{udp_only} is for a UDP address, not a broker"));
                }
            }
            let own = names::segment(if id.is_empty() { "opcua-pubsub" } else { id });
            Transport::Mqtt {
                connection: o.connection(&own, addr)?,
                topics: topics(o.map.get("topics"))?,
            }
        } else {
            for mqtt_only in [
                "topics",
                "username",
                "password",
                "client_id",
                "keep_alive",
                "tls_ca",
            ] {
                if o.map.contains_key(mqtt_only) {
                    return Err(format!(
                        "{mqtt_only} is for an MQTT broker, not a UDP address"
                    ));
                }
            }
            Transport::Udp {
                at: udp_address(addr)?,
                interface: match o.text("interface")? {
                    None => None,
                    Some(text) => Some(text.parse().map_err(|_| {
                        format!("interface {text:?} is an IPv4 address of this host")
                    })?),
                },
            }
        };
        if o.flag("writes", false)? {
            return Err("OPC UA PubSub is read here: a subscriber takes no writes".into());
        }
        let stale_after = match o.map.get("stale_ms") {
            None | Some(Json::Null) => None,
            Some(n) => Some(Duration::from_millis(
                n.as_u64()
                    .filter(|n| *n == 0 || (100..=86_400_000).contains(n))
                    .ok_or("stale_ms is 0 (never) or 100 to 86400000")?,
            )),
        };
        let browse_for = match o.map.get("browse_ms") {
            None | Some(Json::Null) => Duration::from_secs(5),
            Some(n) => Duration::from_millis(
                n.as_u64()
                    .filter(|n| (500..=120_000).contains(n))
                    .ok_or("browse_ms is 500 to 120000")?,
            ),
        };
        Ok(Settings {
            transport,
            namespace: o.namespace("/pubsub")?,
            publishers: publishers(o.map.get("publishers"))?,
            datasets: datasets(o.map.get("datasets"))?,
            discovery: o.flag("discovery", true)?,
            stale_after,
            browse_for,
        })
    }

    /// What the status says is listened to.
    pub fn target(&self) -> String {
        match &self.transport {
            Transport::Udp { at, .. } => format!("opcua-pubsub opc.udp://{at}"),
            Transport::Mqtt { connection, .. } => {
                format!("opcua-pubsub {}", connection.broker_url())
            }
        }
    }

    /// Whether messages from `publisher` are taken.
    pub fn takes(&self, publisher: &str) -> bool {
        self.publishers.is_empty() || self.publishers.iter().any(|p| p == publisher)
    }
}

fn udp_address(addr: &str) -> Result<SocketAddr, String> {
    let bare = addr
        .strip_prefix("opc.udp://")
        .or_else(|| addr.strip_prefix("udp://"))
        .unwrap_or(addr);
    if bare.contains("://") {
        return Err(format!(
            "{addr}: PubSub comes over opc.udp://, mqtt:// or mqtts://"
        ));
    }
    let with_port = if bare.parse::<IpAddr>().is_ok() || !bare.contains(':') {
        format!("{bare}:{PORT}")
    } else {
        bare.to_string()
    };
    let at = with_port
        .parse::<SocketAddr>()
        .ok()
        .or_else(|| with_port.to_socket_addrs().ok()?.next())
        .ok_or_else(|| format!("{addr}: not an address such as opc.udp://239.0.0.1:4840"))?;
    if at.port() == 0 {
        return Err(format!("{addr}: give the port the publishers send to"));
    }
    Ok(at)
}

fn topics(given: Option<&Json>) -> Result<Vec<String>, String> {
    let list = match given {
        None | Some(Json::Null) => vec!["opcua/#".to_string()],
        Some(Json::String(s)) => s
            .split([',', ' ', '\n'])
            .filter(|t| !t.is_empty())
            .map(str::to_string)
            .collect(),
        Some(Json::Array(items)) => items
            .iter()
            .map(|t| t.as_str().map(|t| t.trim().to_string()))
            .collect::<Option<Vec<_>>>()
            .ok_or("topics is a topic filter or a list of them")?,
        Some(other) => return Err(format!("topics is a filter or a list, not {other}")),
    };
    if list.is_empty() || list.len() > 64 {
        return Err("topics names 1 to 64 topic filters".into());
    }
    for t in &list {
        let bad_hash =
            t.contains('#') && (!t.ends_with('#') || (t.len() > 1 && !t.ends_with("/#")));
        let bad_plus = t
            .split('/')
            .any(|level| level.contains('+') && level != "+");
        if t.is_empty() || bad_hash || bad_plus {
            return Err(format!("{t:?} is not an MQTT topic filter"));
        }
    }
    Ok(list)
}

fn publishers(given: Option<&Json>) -> Result<Vec<String>, String> {
    match given {
        None | Some(Json::Null) => Ok(vec![]),
        Some(Json::String(s)) => Ok(s
            .split([',', ' '])
            .filter(|p| !p.is_empty())
            .map(str::to_string)
            .collect()),
        Some(Json::Number(n)) => Ok(vec![n.to_string()]),
        Some(Json::Array(items)) => items
            .iter()
            .map(|p| match p {
                Json::String(s) => Some(s.trim().to_string()),
                Json::Number(n) => Some(n.to_string()),
                _ => None,
            })
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| "publishers is a list of publisher ids".to_string()),
        Some(other) => Err(format!("publishers is a list of ids, not {other}")),
    }
}

/// The metadata of data sets whose publishers do not send it:
/// `[{"publisher": "2234", "writer": 62541, "name": "Boiler", "fields":
/// ["Counter", {"name": "Temp", "type": "Double"}, ...]}]`. Names alone
/// do for Variant and DataValue fields; RawData needs each field's type.
fn datasets(given: Option<&Json>) -> Result<HashMap<(String, u16), Known>, String> {
    let mut out = HashMap::new();
    let items = match given {
        None | Some(Json::Null) => return Ok(out),
        Some(Json::Array(items)) => items,
        Some(other) => return Err(format!("datasets is a list of data sets, not {other}")),
    };
    for (n, item) in items.iter().enumerate() {
        let at = |what: &str| format!("datasets[{n}]: {what}");
        let o = item
            .as_object()
            .ok_or_else(|| at("a data set is an object"))?;
        let publisher = match o.get("publisher") {
            Some(Json::String(s)) if !s.trim().is_empty() => s.trim().to_string(),
            Some(Json::Number(n)) => n.to_string(),
            _ => return Err(at("give its publisher's id")),
        };
        let writer = o
            .get("writer")
            .and_then(Json::as_u64)
            .and_then(|w| u16::try_from(w).ok())
            .ok_or_else(|| at("give its writer's id, 0 to 65535"))?;
        let fields_json = o
            .get("fields")
            .and_then(Json::as_array)
            .filter(|f| !f.is_empty() && f.len() <= opcua_pubsub::MOST_FIELDS)
            .ok_or_else(|| at("fields is a list of its fields, in order"))?;
        let mut fields = Vec::with_capacity(fields_json.len());
        let mut units = Vec::with_capacity(fields_json.len());
        for f in fields_json {
            let (field, unit) = field(f).map_err(|e| at(&e))?;
            fields.push(field);
            units.push(unit);
        }
        for key in o.keys() {
            if !["publisher", "writer", "name", "fields"].contains(&key.as_str()) {
                return Err(at(&format!("{key:?} is not a data set's")));
            }
        }
        let metadata = DataSetMetaData {
            name: o
                .get("name")
                .and_then(Json::as_str)
                .unwrap_or_default()
                .to_string(),
            fields,
            ..DataSetMetaData::default()
        };
        if out
            .insert((publisher, writer), Known { metadata, units })
            .is_some()
        {
            return Err(at("a data set given twice"));
        }
    }
    Ok(out)
}

fn field(json: &Json) -> Result<(FieldMetaData, Option<String>), String> {
    let (name, o) = match json {
        Json::String(name) => (name.trim().to_string(), None),
        Json::Object(o) => (
            o.get("name")
                .and_then(Json::as_str)
                .map(|n| n.trim().to_string())
                .unwrap_or_default(),
            Some(o),
        ),
        _ => return Err("a field is a name or {\"name\", \"type\"}".into()),
    };
    if name.is_empty() {
        return Err("a field has no name".into());
    }
    let mut field = FieldMetaData {
        name,
        ..FieldMetaData::default()
    };
    let Some(o) = o else {
        return Ok((field, None));
    };
    if let Some(ty) = o.get("type").and_then(Json::as_str) {
        let builtin = builtin(ty).ok_or_else(|| {
            format!("{ty:?} is not a built-in type, such as Boolean, Int32, Double or String")
        })?;
        field.builtin = builtin.id();
        field.data_type = opcua_pubsub::NodeId::numeric(0, u32::from(builtin.id()));
    }
    if let Some(n) = o.get("max_length").and_then(Json::as_u64) {
        field.max_string_length = u32::try_from(n).map_err(|_| "max_length is too large")?;
    }
    if let Some(dims) = o.get("dimensions").and_then(Json::as_array) {
        field.array_dimensions = dims
            .iter()
            .map(|d| d.as_u64().and_then(|d| u32::try_from(d).ok()))
            .collect::<Option<Vec<_>>>()
            .ok_or("dimensions is a list of lengths")?;
        field.value_rank = field.array_dimensions.len() as i32;
    }
    let unit = o
        .get("unit")
        .and_then(Json::as_str)
        .map(|u| u.trim().to_string())
        .filter(|u| !u.is_empty());
    for key in o.keys() {
        if !["name", "type", "max_length", "dimensions", "unit"].contains(&key.as_str()) {
            return Err(format!("{key:?} is not a field's"));
        }
    }
    Ok((field, unit))
}

/// A built-in type by its name, case ignored.
pub(super) fn builtin(name: &str) -> Option<BuiltinType> {
    (1..=25)
        .filter_map(BuiltinType::from_id)
        .find(|t| t.name().eq_ignore_ascii_case(name.trim()))
}
