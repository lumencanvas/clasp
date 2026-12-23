//! Patterns written without the leading `/`.

use clasp_core::address::glob_match;

/// Whether `address` matches the subscription pattern `pattern`, as
/// [`glob_match`] reads it, except that a pattern without the leading `/`
/// (deprecated, as 4.x apps wrote them) is given only addresses without
/// one: the router sends each address back in the spelling of the
/// subscription it matched.
pub(super) fn matches(pattern: &str, address: &str) -> bool {
    if !pattern.is_empty() && !pattern.starts_with('/') {
        return !address.is_empty() && !address.starts_with('/') && glob_match(pattern, address);
    }
    glob_match(pattern, address)
}

#[cfg(test)]
mod tests {
    use super::matches;

    #[test]
    fn a_bare_pattern_matches_only_bare_addresses() {
        assert!(matches("**", "room/a"));
        assert!(!matches("**", "/room/a"));
        assert!(matches("room/*", "room/a"));
        assert!(!matches("room/*", "/room/a"));
        assert!(!matches("**", ""));
    }

    #[test]
    fn a_slashed_pattern_matches_only_slashed_addresses() {
        assert!(matches("/**", "/room/a"));
        assert!(!matches("/**", "room/a"));
        assert!(!matches("/room/*", "room/a"));
    }
}
