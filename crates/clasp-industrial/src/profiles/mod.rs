//! MQTT profiles: the devices other software puts on an MQTT broker, as
//! params.
//!
//! Zigbee2MQTT, Z-Wave JS UI, ChirpStack and The Things Stack each put
//! their devices on a broker in a shape of their own. A profile reads that
//! shape: which devices there are, what each one reports (with its type,
//! unit and range when the software says them), whether a device is online,
//! and how a write goes back. The gateway a profile runs in is the same for
//! all of them. Under its namespace it keeps:
//!
//! - `<namespace>/<device>/<point>` for each value, published when it
//!   changes; a device name's `/` folders become address segments;
//! - an ANNOUNCE of every point each time the devices change;
//! - `<namespace>/_quality/<device>/<point>` when a point is not good: its
//!   device or the software is offline, the broker is gone, or the device
//!   has been silent too long;
//! - `<namespace>/_status`, with how many devices are known and offline.
//!
//! Momentary things, such as a button press, are events rather than
//! params. Writes are off unless `writes` is true; a write that is refused,
//! or that the device does not answer, puts the point's last value back.

use clasp_core::Value;
use std::time::Instant;

pub mod chirpstack;
mod gateway;
mod json;
mod link;
mod lorawan;
mod settings;
pub mod ttn;
pub mod zigbee2mqtt;
pub mod zwave;

pub use gateway::ProfileGateway;
pub use settings::Settings;

/// The protocols here, as hosts name them.
pub const PROTOCOLS: &[&str] = &["zigbee2mqtt", "zwave-js-ui", "chirpstack", "ttn"];

/// The options `protocol` takes.
pub fn options(protocol: &str) -> &'static [&'static str] {
    match protocol {
        "zigbee2mqtt" => zigbee2mqtt::OPTIONS,
        "zwave-js-ui" => zwave::OPTIONS,
        "chirpstack" => chirpstack::OPTIONS,
        "ttn" => ttn::OPTIONS,
        _ => &[],
    }
}

/// The gateway for `protocol`, named `name`, on the broker at `addr`.
pub fn create(
    name: &str,
    protocol: &str,
    id: &str,
    addr: &str,
    options: &serde_json::Value,
) -> Result<ProfileGateway, String> {
    let (settings, make): (Settings, gateway::Make) = match protocol {
        "zigbee2mqtt" => {
            let (settings, profile) = zigbee2mqtt::Zigbee2Mqtt::from_options(id, addr, options)?;
            (settings, Box::new(move || Box::new(profile.clone())))
        }
        "zwave-js-ui" => {
            let (settings, profile) = zwave::ZwaveJsUi::from_options(id, addr, options)?;
            (settings, Box::new(move || Box::new(profile.clone())))
        }
        "chirpstack" => {
            let (settings, profile) = chirpstack::ChirpStack::from_options(id, addr, options)?;
            (settings, Box::new(move || Box::new(profile.clone())))
        }
        "ttn" => {
            let (settings, profile) = ttn::ThingsStack::from_options(id, addr, options)?;
            (settings, Box::new(move || Box::new(profile.clone())))
        }
        _ => return Err(format!("{protocol} is not an MQTT profile")),
    };
    Ok(ProfileGateway::new(name, settings, make))
}

/// A point a profile describes.
#[derive(Clone, Debug, PartialEq)]
pub struct Spec {
    /// The profile's own name for the point, as its writes need it.
    pub key: String,
    /// Where the point goes under its device, `/` between folders.
    pub path: String,
    /// The type as ANNOUNCE says it: `bool`, `i64`, `f64`, `string`,
    /// `bytes`, `array` or `map`.
    pub datatype: &'static str,
    pub unit: Option<String>,
    pub range: Option<(f64, f64)>,
    pub description: Option<String>,
    /// The device reports a value for it.
    pub readable: bool,
    pub writable: bool,
    /// Momentary: each value is an event, not a param.
    pub event: bool,
}

impl Spec {
    /// A read-only point of `datatype` at `path`, named `path`.
    pub fn read(path: &str, datatype: &'static str) -> Spec {
        Spec {
            key: path.to_string(),
            path: path.to_string(),
            datatype,
            unit: None,
            range: None,
            description: None,
            readable: true,
            writable: false,
            event: false,
        }
    }

    /// A point learned from its first value: read only, of the value's
    /// type.
    pub fn learned(key: &str, value: &Value) -> Spec {
        Spec::read(key, datatype_of(value))
    }
}

/// The type ANNOUNCE says for `value`.
pub fn datatype_of(value: &Value) -> &'static str {
    match value {
        Value::Bool(_) => "bool",
        Value::Int(_) => "i64",
        Value::Float(_) => "f64",
        Value::String(_) | Value::Null => "string",
        Value::Bytes(_) => "bytes",
        Value::Array(_) => "array",
        Value::Map(_) => "map",
    }
}

/// A device a profile describes.
#[derive(Clone, Debug, PartialEq)]
pub struct DeviceSpec {
    /// The profile's own name for the device, which does not change when
    /// the device is renamed.
    pub key: String,
    /// Where its points go under the namespace, `/` between folders.
    pub name: String,
    /// The points the software says it has. Points learned from values
    /// stay beside them.
    pub points: Vec<Spec>,
}

/// What a message from the broker says.
#[derive(Clone, Debug, PartialEq)]
pub enum Happening {
    /// The software is running, or has stopped.
    Source(bool),
    /// Every device there is: any other is gone.
    Devices(Vec<DeviceSpec>),
    /// One device, new or described again.
    Device(DeviceSpec),
    /// A device is online or offline.
    Online(String, bool),
    /// Values a device reported, by point key; an `Err` says why a point
    /// has no good value. A point not described yet is learned.
    Values(String, Vec<(String, Result<Value, String>)>),
    /// A momentary value of a device's point.
    Event(String, String, Value),
    /// The software's answer to the write sent as `Confirm::Answer`.
    Answer(u64, Result<(), String>),
    /// What the status should say while nothing is wrong enough to be an
    /// error, such as no word from the software yet.
    Hint(Option<String>),
    /// Something to send to the broker.
    Send(Out),
}

/// Something sent to the broker.
#[derive(Clone, Debug, PartialEq)]
pub enum Out {
    Publish { topic: String, payload: Vec<u8> },
    Subscribe(Vec<String>),
}

impl Out {
    /// A JSON message.
    pub fn json(topic: String, body: &serde_json::Value) -> Out {
        Out::Publish {
            topic,
            payload: body.to_string().into_bytes(),
        }
    }
}

/// How a write is known to have landed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Confirm {
    /// The device reports a new value for the point.
    Value,
    /// The software answers with this token.
    Answer(u64),
    /// It is queued for the device; nothing more will be heard.
    Queued,
}

/// A write as the broker takes it.
#[derive(Clone, Debug, PartialEq)]
pub struct Write {
    pub out: Vec<Out>,
    pub confirm: Confirm,
}

/// How one piece of software puts its devices on a broker.
pub trait Profile: Send + 'static {
    /// The software's name, as messages say it.
    fn source(&self) -> &'static str;

    /// Publish and subscribe at QoS 0 only (The Things Stack takes no
    /// more).
    fn at_most_once(&self) -> bool {
        false
    }

    /// The broker took the connection: what to subscribe and ask. Called
    /// on each connection, so a profile starts over here.
    fn connected(&mut self, now: Instant) -> Vec<Happening>;

    /// A message from the broker.
    fn message(&mut self, topic: &str, payload: &[u8], now: Instant) -> Vec<Happening>;

    /// Once a second.
    fn tick(&mut self, _now: Instant) -> Vec<Happening> {
        Vec::new()
    }

    /// The write of `value` to `device`'s point `key`, or why it cannot be
    /// sent.
    fn write(&mut self, device: &str, key: &str, value: &Value) -> Result<Write, String>;
}
