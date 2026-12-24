//! Fuzz target for the codec round trip.
//!
//! The relay decodes every frame and encodes it again for each recipient,
//! so whatever decodes must encode, and the encoding must decode to the
//! same message. A failure here is a message the relay accepts and then
//! cannot forward, or forwards changed.
//!
//! Messages are compared as `serde_json::Value`: `Message` has no
//! `PartialEq`, and its maps are `HashMap`s, so their encoded order (and
//! with it the bytes) can differ between two equal messages. One known
//! equivalence is normalized first: SUBSCRIBE options with no field set are
//! the defaults, the same as no options; the binary format writes them as
//! no options, only legacy MessagePack can carry an empty object.

#![no_main]

use clasp_core::codec::{decode_message, encode_message};
use libfuzzer_sys::fuzz_target;
use serde_json::Value;

/// Drops every `"options": {}`, at any depth (BUNDLE nests messages).
fn normalize(value: &mut Value) {
    match value {
        Value::Object(map) => {
            if map
                .get("options")
                .is_some_and(|o| o == &Value::Object(Default::default()))
            {
                map.remove("options");
            }
            map.values_mut().for_each(normalize);
        }
        Value::Array(items) => items.iter_mut().for_each(normalize),
        _ => {}
    }
}

fuzz_target!(|data: &[u8]| {
    let Ok(first) = decode_message(data) else {
        return;
    };
    let encoded = encode_message(&first).expect("a decoded message encodes");
    let second = decode_message(&encoded).expect("an encoded message decodes");
    let (mut a, mut b) = (
        serde_json::to_value(&first).expect("serializes"),
        serde_json::to_value(&second).expect("serializes"),
    );
    normalize(&mut a);
    normalize(&mut b);
    assert_eq!(a, b, "a round trip changed the message");
});
