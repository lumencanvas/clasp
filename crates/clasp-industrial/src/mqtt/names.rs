//! Sparkplug names as address segments.

/// A group, node or device id, or a metric folder, as one address segment:
/// letters, digits, `_`, `-` and `.` kept as they are, anything else `_`.
pub fn segment(name: &str) -> String {
    let mut out = String::new();
    for c in name.trim().chars() {
        if c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.') {
            out.push(c);
        } else if !out.ends_with('_') {
            out.push('_');
        }
    }
    let out: String = out.chars().take(128).collect();
    if out.is_empty() {
        "_".to_string()
    } else {
        out
    }
}

/// A metric name as address segments: its `/` folders each one segment.
#[cfg(any(feature = "sparkplug", feature = "mqtt-profiles"))]
pub fn path(name: &str) -> String {
    let parts: Vec<String> = name
        .split('/')
        .filter(|p| !p.trim().is_empty())
        .map(segment)
        .collect();
    if parts.is_empty() {
        "_".to_string()
    } else {
        parts.join("/")
    }
}

/// Refuses an id Sparkplug does not allow in a topic.
#[cfg(feature = "sparkplug")]
pub fn check_id(what: &str, id: &str) -> Result<(), String> {
    if id.is_empty() || id.contains(['/', '+', '#']) {
        return Err(format!(
            "{what} {id:?} must not be empty or hold '/', '+' or '#'"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_keep_their_case_and_lose_what_an_address_cannot_hold() {
        assert_eq!(segment("Line 3"), "Line_3");
        assert_eq!(segment("Pump*1"), "Pump_1");
        assert_eq!(segment("  "), "_");
    }

    #[cfg(any(feature = "sparkplug", feature = "mqtt-profiles"))]
    #[test]
    fn a_path_is_a_segment_for_each_folder() {
        assert_eq!(path("Inputs/Temp C"), "Inputs/Temp_C");
        assert_eq!(path("Node Control/Rebirth"), "Node_Control/Rebirth");
        assert_eq!(path("/a//b/"), "a/b");
    }

    #[cfg(feature = "sparkplug")]
    #[test]
    fn sparkplug_ids_hold_no_topic_characters() {
        assert!(check_id("group", "Plant1").is_ok());
        assert!(check_id("group", "a/b").is_err());
        assert!(check_id("group", "").is_err());
    }
}
