//! What a bridge's router client says of itself in HELLO.

/// The HELLO feature that marks a client as a bridge, so a console counts
/// it with the bridges rather than by its transport.
pub const BRIDGE_FEATURE: &str = "bridge";

/// The features a bridge's client says it has: a client's usual ones and
/// [`BRIDGE_FEATURE`].
pub fn bridge_features() -> Vec<String> {
    ["param", "event", "stream", BRIDGE_FEATURE]
        .into_iter()
        .map(String::from)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bridge_says_it_is_one() {
        let features = bridge_features();
        assert!(features.iter().any(|f| f == "bridge"));
        assert!(features.iter().any(|f| f == "param"));
    }
}
