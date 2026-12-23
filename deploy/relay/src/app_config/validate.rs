//! Checks on an [`AppConfig`] before the relay applies it.

use super::{AppConfig, WriteCheck};

impl AppConfig {
    /// Refuse an `unless_set` visibility rule without a path, which has no
    /// captures to read.
    pub fn validate(&self) -> Result<(), String> {
        for rule in &self.snapshot_visibility {
            if let (None, Some(unless)) = (&rule.path, &rule.unless_set) {
                return Err(format!(
                    "app config snapshot_visibility: `unless_set` (`{unless}`) needs a `path` \
                     to take its captures from"
                ));
            }
        }
        Ok(())
    }

    /// A warning for each rule path with `**` before its last segment. The
    /// rule matcher ([`super::match_address`]) reads `**` as every remaining
    /// segment and ignores what follows it, so `/app/**/admin` applies its
    /// rule to everything under `/app`, as it did in 4.5.
    pub fn warnings(&self) -> Vec<String> {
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
            }
        }
        paths
            .into_iter()
            .filter(|(_, path)| !doublestar_is_last(path))
            .map(|(section, path)| {
                format!(
                    "app config {section}: `{path}` has `**` before its last segment. `**` \
                     matches every remaining segment, so the rule applies to everything under \
                     `{}`, as in 4.5. Put `**` last",
                    prefix_before_doublestar(path)
                )
            })
            .collect()
    }
}

/// The part of `path` before its first `**` segment.
fn prefix_before_doublestar(path: &str) -> String {
    let segments: Vec<&str> = path.split('/').take_while(|s| *s != "**").collect();
    match segments.join("/") {
        prefix if prefix.is_empty() => "/".to_string(),
        prefix => prefix,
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
        assert!(config(shipped).warnings().is_empty());
        let ok = r#"{"write_rules": [{"path": "/app/{id}/**", "checks": []}],
                     "snapshot_visibility": [{"path": "/app/**", "visible": true}]}"#;
        assert!(config(ok).warnings().is_empty());
    }

    /// A 4.5 app config with such a rule still starts: the rule applies
    /// to everything under the part before `**`, as in 4.5.
    #[test]
    fn a_doublestar_before_the_last_segment_is_warned_about() {
        for (json, prefix) in [
            (r#"{"write_rules": [{"path": "/app/**/admin", "checks": []}]}"#, "`/app`"),
            (
                r#"{"write_rules": [{"path": "/app/x", "checks": [
                {"type": "reject_unless_path_matches", "pattern": "/app/**/x", "message": "no"}]}]}"#,
                "`/app`",
            ),
            (r#"{"snapshot_transforms": [{"path": "/a/**/b", "redact_fields": []}]}"#, "`/a`"),
            (r#"{"snapshot_visibility": [{"path": "/**/b", "visible": false}]}"#, "`/`"),
        ] {
            let config = config(json);
            assert_eq!(config.validate(), Ok(()));
            let warnings = config.warnings();
            assert_eq!(warnings.len(), 1, "{warnings:?}");
            assert!(warnings[0].contains(prefix), "{warnings:?}");
        }
    }

    #[test]
    fn unless_set_without_a_path_is_refused() {
        let json = r#"{"snapshot_visibility": [{"unless_set": "/x", "visible": false}]}"#;
        assert!(config(json).validate().unwrap_err().contains("needs a `path`"));
    }
}
