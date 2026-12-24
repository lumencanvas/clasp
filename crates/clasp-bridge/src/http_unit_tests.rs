//! Unit tests of the HTTP bridge.

use super::*;

#[test]
fn test_config_default() {
    let config = HttpBridgeConfig::default();
    assert!(config.cors_enabled);
    assert!(!config.endpoints.is_empty());
}

#[test]
fn test_value_conversion() {
    let json = serde_json::json!({
        "intensity": 0.75,
        "enabled": true,
        "name": "main light"
    });

    let value = HttpBridge::json_to_value(json.clone());
    let back = HttpBridge::value_to_json(&value);

    assert_eq!(json, back);
}
