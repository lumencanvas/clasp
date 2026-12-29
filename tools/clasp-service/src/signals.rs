//! What a bridge received, as the `signal` lines the app reads.

use clasp_core::{Message, ParamValue, SetMessage, SignalType, SnapshotMessage, Value};

use crate::{value_to_json, Response};

/// What `send_signal` hands a bridge: a SET, or with `held` a value the
/// router held from before, as a snapshot of one. A gateway never writes a
/// held value to its device, and takes a quality reason left from an
/// earlier run as published, so its next good read clears it.
pub fn to_bridge(address: String, value: Value, held: bool) -> Message {
    if held {
        return Message::Snapshot(SnapshotMessage {
            params: vec![ParamValue {
                address,
                value,
                revision: 0,
                writer: None,
                timestamp: None,
            }],
            correlation_id: None,
        });
    }
    Message::Set(SetMessage {
        address,
        value,
        revision: None,
        lock: false,
        unlock: false,
        ttl: None,
    })
}

/// The `signal` responses for one bridge message: one for a SET or a
/// PUBLISH, one per message for a bundle (an OSC sender may put several
/// faders in one bundle), in the bundle's order. Anything else has none.
pub fn responses(bridge_id: &str, message: &Message) -> Vec<Response> {
    let mut out = Vec::new();
    collect(bridge_id, message, &mut out);
    out
}

fn collect(bridge_id: &str, message: &Message, out: &mut Vec<Response>) {
    match message {
        Message::Set(set) => out.push(Response::Signal {
            bridge_id: bridge_id.to_string(),
            address: set.address.clone(),
            value: value_to_json(&set.value),
            signal_type: None,
        }),
        Message::Publish(publish) => out.push(Response::Signal {
            bridge_id: bridge_id.to_string(),
            address: publish.address.clone(),
            // MIDI notes carry their value as the payload.
            value: publish
                .value
                .as_ref()
                .or(publish.payload.as_ref())
                .map(value_to_json)
                .unwrap_or(serde_json::Value::Null),
            signal_type: Some(match publish.signal {
                Some(SignalType::Stream) => "stream",
                _ => "event",
            }),
        }),
        Message::Bundle(bundle) => {
            for message in &bundle.messages {
                collect(bridge_id, message, out);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clasp_core::{BundleMessage, PublishMessage};

    fn set(address: &str, value: i64) -> Message {
        Message::Set(SetMessage {
            address: address.into(),
            value: Value::Int(value),
            revision: None,
            lock: false,
            unlock: false,
            ttl: None,
        })
    }

    fn json(message: &Message) -> Vec<serde_json::Value> {
        responses("b1", message)
            .iter()
            .map(|r| serde_json::to_value(r).unwrap())
            .collect()
    }

    #[test]
    fn a_bundle_gives_one_signal_per_message_in_order() {
        let inner = Message::Bundle(BundleMessage {
            timestamp: None,
            messages: vec![set("/osc/c", 3)],
        });
        let bundle = Message::Bundle(BundleMessage {
            timestamp: Some(1),
            messages: vec![set("/osc/a", 1), set("/osc/b", 2), inner],
        });
        let seen: Vec<(String, i64)> = json(&bundle)
            .iter()
            .map(|s| {
                assert_eq!(s["type"], "signal");
                (
                    s["address"].as_str().unwrap().to_string(),
                    s["value"].as_i64().unwrap(),
                )
            })
            .collect();
        assert_eq!(
            seen,
            [
                ("/osc/a".to_string(), 1),
                ("/osc/b".to_string(), 2),
                ("/osc/c".to_string(), 3)
            ]
        );
    }

    #[test]
    fn an_event_keeps_its_payload_and_says_it_is_an_event() {
        let note = Message::Publish(PublishMessage {
            address: "/midi/default/ch/0/note".into(),
            signal: Some(SignalType::Event),
            value: None,
            payload: Some(Value::Int(60)),
            samples: None,
            rate: None,
            id: None,
            phase: None,
            timestamp: None,
            timeline: None,
        });
        let signals = json(&note);
        assert_eq!(signals[0]["value"], 60);
        assert_eq!(signals[0]["signal_type"], "event");
        // A SET has no signal type.
        assert!(json(&set("/a", 1))[0].get("signal_type").is_none());
    }

    #[test]
    fn a_held_value_goes_to_the_bridge_as_held() {
        let Message::Snapshot(held) = to_bridge("/s7/sp".into(), Value::Int(5), true) else {
            panic!("a held value is a snapshot");
        };
        assert_eq!(held.params.len(), 1);
        assert_eq!(held.params[0].address, "/s7/sp");
        assert!(matches!(
            to_bridge("/s7/sp".into(), Value::Int(5), false),
            Message::Set(_)
        ));
    }
}
