//! Checks on an [`AppConfig`] before the relay applies it.

use super::{AppConfig, WriteCheck};

impl AppConfig {
    /// Refuse a rule path with `**` before its last segment, and an
    /// `unless_set` visibility rule without a path. The rule
    /// matcher ([`super::match_address`]) reads `**` as every remaining
    /// segment and ignores what follows it, so `/app/**/admin` would apply
    /// its rule to everything under `/app`.
    pub fn validate(&self) -> Result<(), String> {
        let mut paths: Vec<(&str, &str)> = Vec::new();
        for rule in &self.write_rules {
            paths.push(("write_rules", &rule.path));
            for check in rule.pre_checks.iter().chain(&rule.checks) {
                if let WriteCheck::RejectUnlessPathMatches { pattern, .. } = check {
                    paths.push(("reject_unless_path_matches", pattern));
                }
            }
        }
        for transform in &self.snapshot_transforms {
            paths.push(("snapshot_transforms", &transform.path));
        }
        for rule in &self.snapshot_visibility {
            if let Some(path) = &rule.path {
                paths.push(("snapshot_visibility", path));
            } else if let Some(unless) = &rule.unless_set {
                return Err(format!(
                    "app config snapshot_visibility: `unless_set` (`{unless}`) needs a `path` \
                     to take its captures from"
                ));
            }
        }
        match paths
            .into_iter()
            .find(|(_, path)| !doublestar_is_last(path))
        {
            Some((section, path)) => Err(format!(
                "app config {section}: `{path}` has `**` before its last segment; \
                 `**` matches every remaining segment, so it must come last"
            )),
            None => Ok(()),
        }
    }
}

/// Whether `**` appears in `path` only as its last segment, if at all.
fn doublestar_is_last(path: &str) -> bool {
    path.split('/').rev().skip(1).all(|segment| segment != "**")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(json: &str) -> AppConfig {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn a_doublestar_only_at_the_end_is_accepted() {
        let shipped = include_str!("../../config/chat.json");
        assert_eq!(config(shipped).validate(), Ok(()));
        let ok = r#"{"write_rules": [{"path": "/app/{id}/**", "checks": []}],
                     "snapshot_visibility": [{"path": "/app/**", "visible": true}]}"#;
        assert_eq!(config(ok).validate(), Ok(()));
    }

    #[test]
    fn a_doublestar_before_the_last_segment_is_refused() {
        for json in [
            r#"{"write_rules": [{"path": "/app/**/admin", "checks": []}]}"#,
            r#"{"write_rules": [{"path": "/app/x", "checks": [
                {"type": "reject_unless_path_matches", "pattern": "/app/**/x", "message": "no"}]}]}"#,
            r#"{"snapshot_transforms": [{"path": "/a/**/b", "redact_fields": []}]}"#,
            r#"{"snapshot_visibility": [{"path": "/a/**/b", "visible": false}]}"#,
        ] {
            let err = config(json).validate().unwrap_err();
            assert!(err.contains("must come last"), "{err}");
        }
    }
}
