//! Mapping between MQTT topics and CLASP addresses: the adapter's
//! namespace prefix, `+` and `#` as `*` and `**`, and the parent topic a
//! filter ending in `/#` also matches.

use crate::adapters::namespace::prefix;
use crate::bus_interest::BusInterest;
use crate::session::SessionId;
use crate::subscription::{Subscription, SubscriptionManager};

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
    format!("{}/{}", prefix(namespace), clasp_path)
}

/// Convert MQTT topic to CLASP address (for publish)
pub(super) fn mqtt_topic_to_clasp_address(namespace: &str, topic: &str) -> String {
    format!("{}/{}", prefix(namespace), topic)
}

/// Convert CLASP address to MQTT topic
pub(super) fn clasp_address_to_mqtt_topic(namespace: &str, address: &str) -> String {
    let prefix = prefix(namespace);
    address
        .strip_prefix(prefix.as_str())
        .filter(|rest| rest.is_empty() || rest.starts_with('/'))
        .unwrap_or(address)
        .trim_start_matches('/')
        .to_string()
}

/// Hold the extra subscription `parent_id` for the parent topic of a filter
/// ending in `/#`, or drop the one an earlier SUBSCRIBE of the filter held
/// when `parent` is `None`. Returns the parent's pattern when it is held,
/// and `Err` when it is wanted but cannot be held (the pod is at its bus
/// subject limit), having dropped any earlier one.
pub(super) async fn hold_parent_topic(
    parent: Option<String>,
    session_id: &SessionId,
    parent_id: u32,
    subscriptions: &SubscriptionManager,
    bus: Option<&BusInterest>,
) -> std::result::Result<Option<String>, ()> {
    let wanted = parent.is_some();
    if let Some(parent) = parent {
        if let Ok(subscription) = Subscription::new(
            parent_id,
            session_id.clone(),
            &parent,
            vec![],
            Default::default(),
        ) {
            let interest = match bus {
                Some(bus) => bus.add(session_id, parent_id, &parent).await,
                None => true,
            };
            if interest {
                subscriptions.add(subscription);
                return Ok(Some(parent));
            }
        }
    }
    subscriptions.remove(session_id, parent_id);
    if let Some(bus) = bus {
        bus.remove(session_id, parent_id).await;
    }
    if wanted {
        Err(())
    } else {
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_namespace_without_a_leading_slash_still_makes_addresses() {
        for ns in ["mqtt", "/mqtt", "/mqtt/", "mqtt/"] {
            assert_eq!(mqtt_topic_to_clasp_address(ns, "a/b"), "/mqtt/a/b");
            assert_eq!(mqtt_topic_to_clasp_pattern(ns, "a/#"), "/mqtt/a/**");
            assert_eq!(clasp_address_to_mqtt_topic(ns, "/mqtt/a/b"), "a/b");
        }
        assert_eq!(mqtt_topic_to_clasp_address("", "a/b"), "/a/b");
        assert_eq!(clasp_address_to_mqtt_topic("", "/a/b"), "a/b");
    }
}
