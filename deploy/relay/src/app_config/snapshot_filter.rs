//! Rule-based visibility and redaction from the app config, applied by the
//! router to every value it sends a session.

use super::{match_address, substitute, SnapshotTransform, VisibilityMode, VisibilityRule};
use clasp_core::Value;
use clasp_router::{RouterState, Session, SnapshotFilter, Visibility};
use std::collections::HashMap;

/// Generic rule-based snapshot filter. Implements `SnapshotFilter`.
pub struct RuleSnapshotFilter {
    transforms: Vec<SnapshotTransform>,
    visibility: Vec<VisibilityRule>,
}

impl RuleSnapshotFilter {
    pub fn new(transforms: Vec<SnapshotTransform>, visibility: Vec<VisibilityRule>) -> Self {
        Self {
            transforms,
            visibility,
        }
    }

    /// Apply matching transforms (redact fields) to a ParamValue.
    fn apply_transforms(&self, mut pv: clasp_core::ParamValue) -> clasp_core::ParamValue {
        for transform in &self.transforms {
            if match_address(&transform.path, &pv.address).is_some() {
                if let Value::Map(ref mut map) = pv.value {
                    for field in &transform.redact_fields {
                        map.remove(field.as_str());
                    }
                }
            }
        }
        pv
    }

    /// The first visibility rule that matches `address`: by substring with
    /// `path_contains`, by pattern with `path`, and a rule with neither is a
    /// catch-all.
    fn first_rule(&self, address: &str) -> Option<&VisibilityRule> {
        self.visibility.iter().find(|rule| {
            if let Some(ref contains) = rule.path_contains {
                address.contains(contains.as_str())
            } else if let Some(ref pattern) = rule.path {
                match_address(pattern, address).is_some()
            } else {
                true
            }
        })
    }

    /// Check if a path is visible to the session (first-match rule wins).
    fn is_visible(&self, address: &str, session_id: &str, state: &RouterState) -> bool {
        if let Some(rule) = self.first_rule(address) {
            if let (Some(unless), Some(pattern)) = (&rule.unless_set, &rule.path) {
                if let Some(captures) = match_address(pattern, address) {
                    let addr = substitute(unless, &captures, session_id);
                    if matches!(state.get(&addr), Some(v) if !matches!(v, Value::Null)) {
                        return false;
                    }
                }
            }
            return match &rule.visible {
                VisibilityMode::Bool(b) => *b,
                VisibilityMode::Dynamic(mode) => match mode.as_str() {
                    "owner" => {
                        // Extract the owner segment from the address
                        if let Some(ref segment_name) = rule.owner_segment {
                            if let Some(ref pattern) = rule.path {
                                if let Some(captures) = match_address(pattern, address) {
                                    let owner =
                                        captures.get(segment_name.as_str()).copied().unwrap_or("");
                                    if owner == session_id {
                                        return true;
                                    }
                                    // Check if sub-path is public
                                    if let Some(ref public_sub) = rule.public_sub {
                                        // Use pattern structure to find the sub-path after
                                        // the owner segment (avoids fragile string searching)
                                        let pat_segments: Vec<&str> = pattern.split('/').collect();
                                        let addr_segments: Vec<&str> = address.split('/').collect();
                                        if let Some(owner_idx) = pat_segments.iter().position(|s| {
                                            s.starts_with('{')
                                                && s.ends_with('}')
                                                && &s[1..s.len() - 1] == segment_name.as_str()
                                        }) {
                                            if owner_idx + 1 < addr_segments.len() {
                                                let sub_path =
                                                    addr_segments[owner_idx + 1..].join("/");
                                                if sub_path == *public_sub
                                                    || sub_path
                                                        .starts_with(&format!("{}/", public_sub))
                                                {
                                                    return true;
                                                }
                                            }
                                        }
                                    }
                                    false
                                } else {
                                    false
                                }
                            } else {
                                false
                            }
                        } else {
                            false
                        }
                    }
                    "require_state_not_null" => {
                        if let Some(ref lookup) = rule.lookup {
                            if let Some(ref pattern) = rule.path {
                                if let Some(captures) = match_address(pattern, address) {
                                    let addr = substitute(lookup, &captures, session_id);
                                    matches!(state.get(&addr), Some(v) if !matches!(v, Value::Null))
                                } else {
                                    false
                                }
                            } else {
                                // No path pattern, just substitute session
                                let addr = substitute(lookup, &HashMap::new(), session_id);
                                matches!(state.get(&addr), Some(v) if !matches!(v, Value::Null))
                            }
                        } else {
                            false
                        }
                    }
                    _ => {
                        tracing::warn!("Unknown visibility mode: '{}', defaulting to hidden", mode);
                        false
                    }
                },
            };
        }

        // No rule matched = visible
        true
    }
}

impl SnapshotFilter for RuleSnapshotFilter {
    fn filter_snapshot(
        &self,
        params: Vec<clasp_core::ParamValue>,
        session: &Session,
        state: &RouterState,
    ) -> Vec<clasp_core::ParamValue> {
        let session_id = session.subject.as_deref().unwrap_or("");

        params
            .into_iter()
            .filter_map(|pv| {
                // Check visibility first (first-match)
                if !self.is_visible(&pv.address, session_id, state) {
                    return None;
                }
                // Apply transforms (all matching)
                Some(self.apply_transforms(pv))
            })
            .collect()
    }

    /// Decided once per message for every recipient: a rule of `true` or
    /// `false` does not depend on the session, an `owner` or state rule
    /// does, as does any rule with `unless_set`, and a redaction is the
    /// same for everyone.
    fn classify(&self, address: &str) -> Visibility {
        let rule = self.first_rule(address);
        match rule.map(|rule| &rule.visible) {
            Some(VisibilityMode::Bool(false)) => Visibility::Hidden,
            // `unless_set` depends on who is reading, whatever `visible` says.
            _ if rule.is_some_and(|rule| rule.unless_set.is_some()) => Visibility::PerRecipient,
            Some(VisibilityMode::Dynamic(_)) => Visibility::PerRecipient,
            None | Some(VisibilityMode::Bool(true)) => {
                if self
                    .transforms
                    .iter()
                    .any(|t| match_address(&t.path, address).is_some())
                {
                    Visibility::Redacted
                } else {
                    Visibility::Public
                }
            }
        }
    }
}
