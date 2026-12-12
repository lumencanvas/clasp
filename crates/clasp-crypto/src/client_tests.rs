use super::inner::to_wire;
use crate::types::E2EEnvelope;
use clasp_core::Value;

/// Envelopes, announcements and key exchange messages go out as maps. As
/// JSON strings, the JS client passed Rust-to-JS envelopes through still
/// encrypted (its envelope check wants an object).
#[test]
fn an_envelope_goes_out_as_a_map() {
    let envelope = E2EEnvelope {
        _e2e: 1,
        v: 2,
        from: "alice".to_string(),
        ct: "Y3Q=".to_string(),
        iv: "aXY=".to_string(),
    };
    let Value::Map(map) = to_wire(&envelope).unwrap() else {
        panic!("not a map");
    };
    assert_eq!(map.get("_e2e"), Some(&Value::Int(1)));
    assert_eq!(map.get("v"), Some(&Value::Int(2)));
    assert_eq!(map.get("from"), Some(&Value::String("alice".to_string())));
    assert_eq!(map.get("ct"), Some(&Value::String("Y3Q=".to_string())));
}
