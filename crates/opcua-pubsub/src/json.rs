//! The JSON message mapping (Part 14, 7.2.5), as sent over MQTT and other
//! brokers. Publishers differ in what they send: field values may be
//! plain JSON, reversible Variants of version 1.04 (`{"Type":6,"Body":42}`)
//! or 1.05 (`{"UaType":6,"Value":42}`), or DataValues with a status and a
//! time. All of them read here, and the value is given as plain JSON.

use serde_json::{json, Map, Value as Json};

use crate::dataset::MessageKind;
use crate::error::{Error, Result};
use crate::metadata::{ConfigurationVersion, DataSetMetaData, FieldMetaData};
use crate::time::DateTime;
use crate::types::{LocalizedText, StatusCode};

/// A JSON message.
#[derive(Debug, Clone, PartialEq)]
pub enum JsonMessage {
    Data(JsonNetworkMessage),
    MetaData(JsonMetaData),
    /// Another kind, by its MessageType (`ua-status` and the like).
    Other(String),
}

/// Data set messages and who sent them.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct JsonNetworkMessage {
    pub message_id: Option<String>,
    pub publisher_id: Option<String>,
    pub writer_group: Option<String>,
    pub dataset_class_id: Option<String>,
    pub messages: Vec<JsonDataSetMessage>,
}

/// One data set sample, its fields by name. They come in the order of
/// serde_json's map: sorted by name, unless its `preserve_order` feature
/// is on in the build.
#[derive(Debug, Clone, PartialEq)]
pub struct JsonDataSetMessage {
    pub writer_id: Option<u16>,
    pub writer_name: Option<String>,
    /// Set when the message came without a network message around it.
    pub publisher_id: Option<String>,
    pub writer_group: Option<String>,
    pub sequence: Option<u32>,
    pub major_version: Option<u32>,
    pub minor_version: Option<u32>,
    pub timestamp: Option<DateTime>,
    pub status: Option<StatusCode>,
    pub kind: MessageKind,
    pub fields: Vec<JsonField>,
}

/// A field and its value.
#[derive(Debug, Clone, PartialEq)]
pub struct JsonField {
    pub name: String,
    /// The value as plain JSON.
    pub value: Json,
    /// The built-in type, when a reversible encoding gave it.
    pub ua_type: Option<u8>,
    pub status: Option<StatusCode>,
    pub source_timestamp: Option<DateTime>,
}

/// A data set's metadata, from a `ua-metadata` message.
#[derive(Debug, Clone, PartialEq)]
pub struct JsonMetaData {
    pub publisher_id: Option<String>,
    pub writer_id: Option<u16>,
    pub writer_name: Option<String>,
    pub metadata: DataSetMetaData,
    /// Each field's engineering unit, by the fields' order.
    pub units: Vec<Option<String>>,
}

/// Read a JSON message, or an array of them.
pub fn decode(bytes: &[u8]) -> Result<Vec<JsonMessage>> {
    let json: Json = serde_json::from_slice(bytes)
        .map_err(|e| Error::invalid(format!("the message is not JSON: {e}")))?;
    match json {
        Json::Array(items) => items.iter().map(one).collect(),
        other => Ok(vec![one(&other)?]),
    }
}

fn one(json: &Json) -> Result<JsonMessage> {
    let o = json
        .as_object()
        .ok_or_else(|| Error::invalid("a PubSub JSON message is an object"))?;
    let kind = o.get("MessageType").and_then(Json::as_str).unwrap_or("");
    if kind == "ua-metadata" {
        return Ok(JsonMessage::MetaData(metadata(o)?));
    }
    if let Some(messages) = o.get("Messages") {
        if !kind.is_empty() && kind != "ua-data" {
            return Ok(JsonMessage::Other(kind.to_string()));
        }
        let messages = match messages {
            Json::Array(items) => items.iter().map(dataset).collect::<Result<_>>()?,
            Json::Object(_) => vec![dataset(messages)?],
            Json::Null => Vec::new(),
            _ => return Err(Error::invalid("Messages is neither an array nor an object")),
        };
        return Ok(JsonMessage::Data(JsonNetworkMessage {
            message_id: text(o.get("MessageId")),
            publisher_id: text(o.get("PublisherId")),
            writer_group: text(o.get("WriterGroupName")),
            dataset_class_id: text(o.get("DataSetClassId")),
            messages,
        }));
    }
    if o.contains_key("Payload") {
        // A data set message without a network message around it.
        let message = dataset(json)?;
        return Ok(JsonMessage::Data(JsonNetworkMessage {
            publisher_id: message.publisher_id.clone(),
            writer_group: message.writer_group.clone(),
            messages: vec![message],
            ..JsonNetworkMessage::default()
        }));
    }
    if kind.is_empty() {
        return Err(Error::invalid(
            "the JSON has neither Messages nor a Payload",
        ));
    }
    Ok(JsonMessage::Other(kind.to_string()))
}

fn dataset(json: &Json) -> Result<JsonDataSetMessage> {
    let o = json
        .as_object()
        .ok_or_else(|| Error::invalid("a data set message is an object"))?;
    let kind = match o.get("MessageType").and_then(Json::as_str) {
        None | Some("ua-keyframe") => MessageKind::KeyFrame,
        Some("ua-deltaframe") => MessageKind::DeltaFrame,
        Some("ua-event") => MessageKind::Event,
        Some("ua-keepalive") => MessageKind::KeepAlive,
        Some(other) => {
            return Err(Error::unsupported(format!(
                "a data set message of the type {other:?}"
            )))
        }
    };
    let version = o.get("MetaDataVersion").and_then(Json::as_object);
    let fields = match o.get("Payload") {
        Some(Json::Object(payload)) => payload.iter().map(|(k, v)| field(k, v)).collect(),
        None | Some(Json::Null) => Vec::new(),
        Some(_) => return Err(Error::invalid("a Payload is an object of fields")),
    };
    Ok(JsonDataSetMessage {
        writer_id: number(o.get("DataSetWriterId")).and_then(|n| u16::try_from(n).ok()),
        writer_name: text(o.get("DataSetWriterName")),
        publisher_id: text(o.get("PublisherId")),
        writer_group: text(o.get("WriterGroupName")),
        sequence: number(o.get("SequenceNumber")).and_then(|n| u32::try_from(n).ok()),
        major_version: version
            .and_then(|v| number(v.get("MajorVersion")))
            .and_then(|n| u32::try_from(n).ok()),
        minor_version: version
            .and_then(|v| number(v.get("MinorVersion")))
            .or_else(|| number(o.get("MinorVersion")))
            .and_then(|n| u32::try_from(n).ok()),
        timestamp: o
            .get("Timestamp")
            .and_then(Json::as_str)
            .and_then(DateTime::parse_rfc3339),
        status: status(o.get("Status")),
        kind,
        fields,
    })
}

/// The keys a DataValue or a reversible Variant is made of.
const WRAPPER_KEYS: &[&str] = &[
    "UaType",
    "Type",
    "Value",
    "Body",
    "Dimensions",
    "Status",
    "StatusCode",
    "SourceTimestamp",
    "SourcePicoseconds",
    "ServerTimestamp",
    "ServerPicoseconds",
];

fn field(name: &str, json: &Json) -> JsonField {
    let mut out = JsonField {
        name: name.to_string(),
        value: json.clone(),
        ua_type: None,
        status: None,
        source_timestamp: None,
    };
    let Json::Object(o) = json else {
        return out;
    };
    if o.is_empty() {
        out.value = Json::Null;
        return out;
    }
    if !o.keys().all(|k| WRAPPER_KEYS.contains(&k.as_str())) {
        // A structure in the non-reversible form: keep it as it is.
        return out;
    }
    let (value, ua_type) = variant(o);
    out.value = value;
    out.ua_type = ua_type;
    out.status = status(o.get("StatusCode").or_else(|| o.get("Status")));
    out.source_timestamp = o
        .get("SourceTimestamp")
        .and_then(Json::as_str)
        .and_then(DateTime::parse_rfc3339);
    out
}

/// The value of a reversible Variant or of a DataValue's Value, which may
/// itself be a 1.04 Variant.
fn variant(o: &Map<String, Json>) -> (Json, Option<u8>) {
    let ua_type = o
        .get("UaType")
        .or_else(|| o.get("Type"))
        .and_then(Json::as_u64)
        .and_then(|t| u8::try_from(t).ok());
    let inner = o
        .get("Value")
        .or_else(|| o.get("Body"))
        .cloned()
        .unwrap_or(Json::Null);
    if ua_type.is_none() {
        if let Json::Object(inner_o) = &inner {
            let wrapped = inner_o.contains_key("Body") || inner_o.contains_key("UaType");
            if wrapped && inner_o.keys().all(|k| WRAPPER_KEYS.contains(&k.as_str())) {
                return variant(inner_o);
            }
        }
    }
    (inner, ua_type)
}

fn status(json: Option<&Json>) -> Option<StatusCode> {
    match json? {
        Json::Number(n) => n
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .map(StatusCode),
        // A good code may leave out its Code and give only the Symbol.
        Json::Object(o) => Some(StatusCode(
            o.get("Code")
                .and_then(Json::as_u64)
                .and_then(|n| u32::try_from(n).ok())
                .unwrap_or(0),
        )),
        _ => None,
    }
}

/// Text, from a string or a number.
fn text(json: Option<&Json>) -> Option<String> {
    match json? {
        Json::String(s) => Some(s.clone()),
        Json::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// A whole number, from a number or a string of one.
fn number(json: Option<&Json>) -> Option<u64> {
    match json? {
        Json::Number(n) => n.as_u64(),
        Json::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn localized(json: Option<&Json>) -> LocalizedText {
    match json {
        Some(Json::String(s)) => LocalizedText::new(s),
        Some(Json::Object(o)) => LocalizedText {
            locale: text(o.get("Locale")),
            text: text(o.get("Text")),
        },
        _ => LocalizedText::default(),
    }
}

fn metadata(o: &Map<String, Json>) -> Result<JsonMetaData> {
    let m = o
        .get("MetaData")
        .and_then(Json::as_object)
        .ok_or_else(|| Error::invalid("a ua-metadata message has no MetaData"))?;
    let empty = Vec::new();
    let fields_json = m.get("Fields").and_then(Json::as_array).unwrap_or(&empty);
    if fields_json.len() > crate::metadata::MOST_FIELDS {
        return Err(Error::invalid("metadata describes too many fields"));
    }
    let mut fields = Vec::with_capacity(fields_json.len());
    let mut units = Vec::with_capacity(fields_json.len());
    for f in fields_json {
        let empty = Map::new();
        let f = f.as_object().unwrap_or(&empty);
        fields.push(FieldMetaData {
            name: text(f.get("Name")).unwrap_or_default(),
            description: localized(f.get("Description")),
            flags: number(f.get("FieldFlags")).unwrap_or(0) as u16,
            builtin: number(f.get("BuiltInType")).unwrap_or(0) as u8,
            value_rank: f
                .get("ValueRank")
                .and_then(Json::as_i64)
                .map_or(-1, |r| r as i32),
            array_dimensions: f
                .get("ArrayDimensions")
                .and_then(Json::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Json::as_u64)
                        .map(|d| d as u32)
                        .collect()
                })
                .unwrap_or_default(),
            max_string_length: number(f.get("MaxStringLength")).unwrap_or(0) as u32,
            ..FieldMetaData::default()
        });
        units.push(unit(f.get("Properties")));
    }
    let version = m.get("ConfigurationVersion").and_then(Json::as_object);
    let part = |k: &str| {
        version
            .and_then(|v| number(v.get(k)))
            .map_or(0, |n| n as u32)
    };
    Ok(JsonMetaData {
        publisher_id: text(o.get("PublisherId")),
        writer_id: number(o.get("DataSetWriterId")).and_then(|n| u16::try_from(n).ok()),
        writer_name: text(o.get("DataSetWriterName")),
        metadata: DataSetMetaData {
            name: text(m.get("Name")).unwrap_or_default(),
            description: localized(m.get("Description")),
            fields,
            version: ConfigurationVersion {
                major: part("MajorVersion"),
                minor: part("MinorVersion"),
            },
            ..DataSetMetaData::default()
        },
        units,
    })
}

/// The display name of a field's EngineeringUnits property.
fn unit(properties: Option<&Json>) -> Option<String> {
    for p in properties?.as_array()? {
        let Some(key) = p.get("Key") else { continue };
        let name = key
            .get("Name")
            .and_then(Json::as_str)
            .or_else(|| key.as_str());
        if name != Some("EngineeringUnits") {
            continue;
        }
        let Some(mut value) = p.get("Value") else {
            continue;
        };
        // Through the Variant and ExtensionObject wrappers to the body.
        for k in ["Value", "Body", "UaBody"] {
            while let Some(inner) = value.get(k) {
                value = inner;
            }
        }
        let Some(display) = value.get("DisplayName") else {
            continue;
        };
        return display
            .get("Text")
            .and_then(Json::as_str)
            .or_else(|| display.as_str())
            .map(str::to_string);
    }
    None
}

impl JsonNetworkMessage {
    /// The message as JSON of version 1.05, each field a DataValue with
    /// its value plain (the non-reversible form most publishers send).
    pub fn to_json(&self) -> Json {
        let messages: Vec<Json> = self
            .messages
            .iter()
            .map(|m| {
                let mut o = Map::new();
                if let Some(id) = m.writer_id {
                    o.insert("DataSetWriterId".into(), json!(id));
                }
                if let Some(name) = &m.writer_name {
                    o.insert("DataSetWriterName".into(), json!(name));
                }
                if let Some(s) = m.sequence {
                    o.insert("SequenceNumber".into(), json!(s));
                }
                if let (Some(major), Some(minor)) = (m.major_version, m.minor_version) {
                    o.insert(
                        "MetaDataVersion".into(),
                        json!({"MajorVersion": major, "MinorVersion": minor}),
                    );
                }
                if let Some(t) = m.timestamp.and_then(|t| t.to_rfc3339()) {
                    o.insert("Timestamp".into(), json!(t));
                }
                if let Some(s) = m.status {
                    o.insert("Status".into(), json!({"Code": s.0}));
                }
                let kind = match m.kind {
                    MessageKind::KeyFrame => "ua-keyframe",
                    MessageKind::DeltaFrame => "ua-deltaframe",
                    MessageKind::Event => "ua-event",
                    MessageKind::KeepAlive => "ua-keepalive",
                };
                o.insert("MessageType".into(), json!(kind));
                let payload: Map<String, Json> = m
                    .fields
                    .iter()
                    .map(|f| {
                        let mut v = Map::new();
                        v.insert("Value".into(), f.value.clone());
                        if let Some(s) = f.status.filter(|s| s.0 != 0) {
                            v.insert("StatusCode".into(), json!({"Code": s.0}));
                        }
                        if let Some(t) = f.source_timestamp.and_then(|t| t.to_rfc3339()) {
                            v.insert("SourceTimestamp".into(), json!(t));
                        }
                        (f.name.clone(), Json::Object(v))
                    })
                    .collect();
                o.insert("Payload".into(), Json::Object(payload));
                Json::Object(o)
            })
            .collect();
        let mut o = Map::new();
        if let Some(id) = &self.message_id {
            o.insert("MessageId".into(), json!(id));
        }
        o.insert("MessageType".into(), json!("ua-data"));
        if let Some(id) = &self.publisher_id {
            o.insert("PublisherId".into(), json!(id));
        }
        if let Some(g) = &self.writer_group {
            o.insert("WriterGroupName".into(), json!(g));
        }
        o.insert("Messages".into(), Json::Array(messages));
        Json::Object(o)
    }
}
