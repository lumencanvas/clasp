//! The namespace an adapter puts in front of the addresses it makes.

/// The namespace as an address prefix: with a leading `/` and no trailing
/// one, so a namespace configured as `osc` or `/osc/` still yields
/// addresses the router accepts (every address must start with `/`).
/// An empty namespace, or `/`, is no prefix at all.
pub(crate) fn prefix(namespace: &str) -> String {
    let trimmed = namespace.trim_matches('/');
    if trimmed.is_empty() {
        String::new()
    } else {
        format!("/{trimmed}")
    }
}

#[cfg(test)]
mod tests {
    use super::prefix;

    #[test]
    fn every_spelling_of_a_namespace_gives_one_prefix() {
        for ns in ["osc", "/osc", "/osc/", "osc/"] {
            assert_eq!(prefix(ns), "/osc");
        }
        assert_eq!(prefix("a/b"), "/a/b");
        assert_eq!(prefix(""), "");
        assert_eq!(prefix("/"), "");
    }
}
