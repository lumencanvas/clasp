//! What a datagram or a broker's message says, in the gateway's terms:
//! samples of data sets, their metadata, and what could not be read.

use opcua_pubsub::json::{self, JsonMessage};
use opcua_pubsub::{
    Body, DataSetMessage, DataValue, DiscoveryResponse, Fields, MessageKind, NetworkMessage,
    PublisherId, Reassembler,
};
use std::collections::HashMap;
use std::time::Instant;

use super::sets::{Key, Kind, Known, Reading, Sample, Slot};
use super::values;

/// What one message says.
pub enum Heard {
    Sample(Key, Sample),
    /// RawData from a writer whose metadata is not known: its bytes cannot
    /// be read yet.
    Waiting(Key),
    Metadata(Key, Known),
    /// Secured: read no further.
    Unsupported(&'static str),
    Bad(String),
}

/// A UADP message. `publisher` names a publisher that gives no id of its
/// own: the sender's address, or the topic's publisher. A chunk goes to
/// `chunks` and says nothing until its message is whole.
pub fn uadp(
    bytes: &[u8],
    publisher: &str,
    known: &HashMap<Key, Known>,
    chunks: &mut Reassembler,
) -> Vec<Heard> {
    let mut message = match NetworkMessage::decode(bytes) {
        Ok(m) => m,
        Err(e) => return vec![Heard::Bad(format!("UADP: {e}"))],
    };
    if matches!(message.body, Body::Chunk(_)) {
        // Pieces from publishers with no id are told apart by sender.
        if message.publisher_id.is_none() {
            message.publisher_id = Some(PublisherId::String(publisher.to_string()));
        }
        message = match chunks.add(message, Instant::now()) {
            Ok(Some(whole)) => whole,
            Ok(None) => return vec![],
            Err(e) => return vec![Heard::Bad(format!("UADP chunk: {e}"))],
        };
    }
    let publisher = message
        .publisher_id
        .as_ref()
        .map_or_else(|| publisher.to_string(), |p| p.to_string());
    match message.body {
        Body::DataSets(sets) => sets
            .into_iter()
            .filter(|s| s.valid)
            .map(|set| dataset(&publisher, set, known))
            .collect(),
        Body::DiscoveryResponse(DiscoveryResponse::MetaData {
            writer_id,
            metadata,
            status,
            ..
        }) if !status.is_bad() => vec![Heard::Metadata(
            Key::new(publisher, writer_id),
            Known::of(*metadata),
        )],
        Body::DiscoveryResponse(_) | Body::DiscoveryRequest(_) => vec![],
        Body::Secured => vec![Heard::Unsupported("secured")],
        // Whole by now.
        Body::Chunk(_) => vec![],
    }
}

fn dataset(publisher: &str, set: DataSetMessage, known: &HashMap<Key, Known>) -> Heard {
    let key = Key::new(publisher, set.writer_id.unwrap_or(0));
    let kind = match set.kind {
        MessageKind::KeyFrame => Kind::Data,
        MessageKind::DeltaFrame => Kind::Delta,
        MessageKind::Event => Kind::Event,
        MessageKind::KeepAlive => Kind::KeepAlive,
    };
    let fields = match &set.fields {
        Fields::Raw(_) => {
            let Some(k) = known.get(&key) else {
                return Heard::Waiting(key);
            };
            match set.values(&k.metadata) {
                Ok(v) => indexed(&v),
                Err(e) => {
                    return Heard::Bad(format!(
                        "{}/{}: RawData does not match its metadata: {e}",
                        key.publisher, key.writer
                    ))
                }
            }
        }
        Fields::Values(v) => indexed(v),
        Fields::Changes(c) => c
            .iter()
            .map(|(i, d)| (Slot::Index(usize::from(*i)), reading(d)))
            .collect(),
        Fields::None => Vec::new(),
    };
    Heard::Sample(
        key,
        Sample {
            kind,
            sequence: set.sequence.map(u32::from),
            wrap: 1 << 16,
            status: set.status,
            name: None,
            fields,
        },
    )
}

fn indexed(values: &[DataValue]) -> Vec<(Slot, Reading)> {
    values
        .iter()
        .enumerate()
        .map(|(i, d)| (Slot::Index(i), reading(d)))
        .collect()
}

fn reading(d: &DataValue) -> Reading {
    let rank = if matches!(d.value, opcua_pubsub::Variant::Array(_)) {
        1
    } else {
        -1
    };
    Reading {
        value: values::from_variant(&d.value),
        status: d.status,
        datatype: d
            .value
            .builtin_type()
            .and_then(|t| values::datatype(t.id(), rank)),
    }
}

/// A JSON message, or several.
pub fn json(bytes: &[u8], publisher: &str) -> Vec<Heard> {
    let messages = match json::decode(bytes) {
        Ok(m) => m,
        Err(e) => return vec![Heard::Bad(format!("JSON: {e}"))],
    };
    let mut out = Vec::new();
    for message in messages {
        match message {
            JsonMessage::Data(network) => {
                for set in network.messages {
                    let from = set
                        .publisher_id
                        .clone()
                        .or_else(|| network.publisher_id.clone())
                        .unwrap_or_else(|| publisher.to_string());
                    let writer = set
                        .writer_id
                        .map(|w| w.to_string())
                        .or_else(|| set.writer_name.clone())
                        .unwrap_or_else(|| "0".into());
                    let kind = match set.kind {
                        MessageKind::KeyFrame => Kind::Data,
                        MessageKind::DeltaFrame => Kind::Delta,
                        MessageKind::Event => Kind::Event,
                        MessageKind::KeepAlive => Kind::KeepAlive,
                    };
                    let fields = set
                        .fields
                        .into_iter()
                        .map(|f| {
                            let rank = if f.value.is_array() { 1 } else { -1 };
                            let reading = Reading {
                                value: values::from_json(&f.value),
                                status: f.status,
                                datatype: f.ua_type.and_then(|t| values::datatype(t, rank)),
                            };
                            (Slot::Name(f.name), reading)
                        })
                        .collect();
                    out.push(Heard::Sample(
                        Key::new(from, writer),
                        Sample {
                            kind,
                            sequence: set.sequence,
                            wrap: 1 << 32,
                            status: set.status,
                            name: set.writer_name,
                            fields,
                        },
                    ));
                }
            }
            JsonMessage::MetaData(m) => {
                let from = m.publisher_id.unwrap_or_else(|| publisher.to_string());
                let writer = m
                    .writer_id
                    .map(|w| w.to_string())
                    .or(m.writer_name)
                    .unwrap_or_else(|| "0".into());
                out.push(Heard::Metadata(
                    Key::new(from, writer),
                    Known {
                        metadata: m.metadata,
                        units: m.units,
                    },
                ));
            }
            JsonMessage::Other(_) => {}
        }
    }
    out
}

/// Whether a broker's payload is JSON rather than UADP: UADP's first byte
/// is never `{` or `[`, since its version is 1.
pub fn is_json(payload: &[u8]) -> bool {
    payload
        .iter()
        .find(|b| !b.is_ascii_whitespace())
        .is_some_and(|b| matches!(b, b'{' | b'['))
}

/// The publisher a topic of Part 14's layout names
/// (`<prefix>/<json|uadp>/<data|metadata|...>/<publisher>/...`).
pub fn topic_publisher(topic: &str) -> Option<String> {
    let parts: Vec<&str> = topic.split('/').collect();
    let at = parts.iter().position(|p| *p == "json" || *p == "uadp")?;
    parts
        .get(at + 2)
        .filter(|p| !p.is_empty())
        .map(|p| p.to_string())
}
