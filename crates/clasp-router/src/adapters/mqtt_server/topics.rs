//! Mapping between MQTT topics and CLASP addresses: the adapter's
//! namespace prefix, `+` and `#` as `*` and `**`, and the parent topic a
//! filter ending in `/#` also matches.

/// Set on the id of the extra subscription a filter ending in `/#` holds
/// for its parent topic (see [`parent_topic`]).
pub(super) const PARENT_TOPIC: u32 = 1 << 31;

/// The parent topic an MQTT filter ending in `/#` also matches: `a/#`
/// matches `a` (MQTT 3.1.1, 4.7.1.2), which the CLASP pattern it becomes,
/// `a/**`, does not.
pub(super) fn parent_topic(filter: &str) -> Option<&str> {
    filter
        .strip_suffix("/#")
        .filter(|parent| !parent.is_empty())
}

/// Convert MQTT topic filter to CLASP pattern
///
/// MQTT wildcards:
/// - `+` matches a single level (CLASP: `*`)
/// - `#` matches multiple levels (CLASP: `**`); `a/#` also matches `a`,
///   which takes a subscription of its own (see [`parent_topic`])
pub(super) fn mqtt_topic_to_clasp_pattern(namespace: &str, topic: &str) -> String {
    let clasp_path = topic.replace('+', "*").replace('#', "**");
    format!("{}/{}", namespace, clasp_path)
}

/// Convert MQTT topic to CLASP address (for publish)
pub(super) fn mqtt_topic_to_clasp_address(namespace: &str, topic: &str) -> String {
    format!("{}/{}", namespace, topic)
}

/// Convert CLASP address to MQTT topic
pub(super) fn clasp_address_to_mqtt_topic(namespace: &str, address: &str) -> String {
    address
        .strip_prefix(namespace)
        .unwrap_or(address)
        .trim_start_matches('/')
        .to_string()
}
