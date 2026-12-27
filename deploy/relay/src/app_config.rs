//! Declarative application configuration for the CLASP relay.
//!
//! A single JSON file (`--app-config <path>`) defines scopes, write rules, and
//! snapshot rules for any application. No plugins, no separate crates, no Rust
//! compilation to customize behavior.
//!
//! The protocol layer (clasp-core, clasp-router) stays app-agnostic. This module
//! provides a generic rule engine that replaces hardcoded chat validators.

use clasp_core::Value;
use clasp_router::{RouterState, Session, WriteValidator};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

mod explain;
mod snapshot_filter;
mod validate;

pub use explain::{Checked, Explained};
pub use snapshot_filter::RuleSnapshotFilter;

// ---------------------------------------------------------------------------
// Config types
// ---------------------------------------------------------------------------

/// Top-level application config loaded from `--app-config`.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct AppConfig {
    /// Scope templates with `{userId}` placeholder, e.g. `"read:/chat/user/{userId}/**"`.
    #[serde(default)]
    pub scopes: Vec<String>,

    /// Write validation rules (first-match).
    #[serde(default)]
    pub write_rules: Vec<WriteRule>,

    /// Snapshot field transforms (all matching, not first-match).
    #[serde(default)]
    pub snapshot_transforms: Vec<SnapshotTransform>,

    /// Snapshot visibility rules (first-match).
    #[serde(default)]
    pub snapshot_visibility: Vec<VisibilityRule>,

    /// Rate limit overrides.
    #[serde(default)]
    pub rate_limits: Option<RateLimitConfig>,
}

/// A write validation rule.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct WriteRule {
    /// Path pattern with `{named}` captures, e.g. `/chat/room/{roomId}/meta`.
    pub path: String,

    /// If true, null writes skip `checks` (but `pre_checks` still run).
    #[serde(default)]
    pub allow_null_write: bool,

    /// `"all"` (default): every check must pass. `"any"`: at least one check must pass.
    #[serde(default = "default_check_mode")]
    pub mode: CheckMode,

    /// Checks that always run, even for null writes when `allow_null_write` is true.
    /// Uses `mode: "all"` unconditionally.
    #[serde(default)]
    pub pre_checks: Vec<WriteCheck>,

    /// The main checks to evaluate. Skipped for null writes when `allow_null_write` is true.
    pub checks: Vec<WriteCheck>,
}

/// How multiple checks within a rule combine.
#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum CheckMode {
    All,
    Any,
}

fn default_check_mode() -> CheckMode {
    CheckMode::All
}

/// Individual check within a write rule.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "type")]
pub enum WriteCheck {
    /// Look up `lookup` in state, extract `field` from the Map, compare to session subject.
    /// A `lookup` of `{address}` is the address being written.
    #[serde(rename = "state_field_equals_session")]
    StateFieldEqualsSession {
        lookup: String,
        field: String,
        #[serde(default)]
        allow_if_missing: bool,
    },

    /// Look up `lookup` in state, pass if the value exists and is not null.
    #[serde(rename = "state_not_null")]
    StateNotNull { lookup: String },

    /// Look up `lookup` in state, pass if it is missing or null (for
    /// example: no ban recorded for the writer).
    #[serde(rename = "state_null")]
    StateNull { lookup: String },

    /// Extract `field` from the written value, compare to session subject.
    /// With `allow_null`, writing null (a delete) passes too.
    #[serde(rename = "value_field_equals_session")]
    ValueFieldEqualsSession {
        field: String,
        #[serde(default)]
        allow_null: bool,
    },

    /// A named segment from the path pattern must equal the session subject.
    #[serde(rename = "segment_equals_session")]
    SegmentEqualsSession { segment: String },

    /// A named segment must NOT equal `field` of the Map at `lookup` (for
    /// example: no one may ban the room's creator). Passes when the state
    /// or the field is missing.
    #[serde(rename = "segment_not_state_field")]
    SegmentNotStateField {
        segment: String,
        lookup: String,
        field: String,
    },

    /// Pass if either `lookup_a` or `lookup_b` exists and is not null in state.
    #[serde(rename = "either_state_not_null")]
    EitherStateNotNull { lookup_a: String, lookup_b: String },

    /// Extract `field` from the written value, require it exists (non-null string).
    #[serde(rename = "require_value_field")]
    RequireValueField { field: String },

    /// Reject writes to addresses matching the rule path that DON'T match a
    /// more specific pattern. Used to reject malformed paths.
    #[serde(rename = "reject_unless_path_matches")]
    RejectUnlessPathMatches { pattern: String, message: String },
}

/// Snapshot field transform (redaction).
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SnapshotTransform {
    /// Path pattern to match.
    pub path: String,

    /// Fields to remove from Map values.
    #[serde(default)]
    pub redact_fields: Vec<String>,
}

/// Snapshot visibility rule (first-match).
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct VisibilityRule {
    /// If set, match only addresses containing this substring.
    #[serde(default)]
    pub path_contains: Option<String>,

    /// If set, match only addresses matching this path pattern.
    #[serde(default)]
    pub path: Option<String>,

    /// Visibility: `true`, `false`, `"owner"`, or `"require_state_not_null"`.
    pub visible: VisibilityMode,

    /// For `"owner"` mode: which path segment must equal the session subject.
    #[serde(default)]
    pub owner_segment: Option<String>,

    /// For `"require_state_not_null"`: lookup template.
    #[serde(default)]
    pub lookup: Option<String>,

    /// For `"owner"` mode: sub-path that is publicly visible even for non-owners.
    #[serde(default)]
    pub public_sub: Option<String>,

    /// Hidden, whatever `visible` says, while this state is set (not null),
    /// for example a ban recorded for the session. Takes the rule's path
    /// captures and `{session}`; needs `path`.
    #[serde(default)]
    pub unless_set: Option<String>,
}

/// How visibility is determined.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(untagged)]
pub enum VisibilityMode {
    /// Static: always visible or always hidden.
    Bool(bool),
    /// Dynamic: `"owner"` or `"require_state_not_null"`.
    Dynamic(String),
}

/// Rate limit configuration.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RateLimitConfig {
    #[serde(default = "default_login_max")]
    pub login_max_attempts: u32,
    #[serde(default = "default_login_window")]
    pub login_window_secs: u64,
    #[serde(default = "default_register_max")]
    pub register_max_attempts: u32,
    #[serde(default = "default_register_window")]
    pub register_window_secs: u64,
}

fn default_login_max() -> u32 { 5 }
fn default_login_window() -> u64 { 60 }
fn default_register_max() -> u32 { 10 }
fn default_register_window() -> u64 { 60 }

impl Default for RateLimitConfig {
    fn default() -> Self {
        Self {
            login_max_attempts: default_login_max(),
            login_window_secs: default_login_window(),
            register_max_attempts: default_register_max(),
            register_window_secs: default_register_window(),
        }
    }
}

// ---------------------------------------------------------------------------
// Path pattern matching
// ---------------------------------------------------------------------------

/// Match a pattern like `/chat/room/{roomId}/admin/{targetId}` against an address.
///
/// Returns named captures if the pattern matches.
///
/// - `{name}` captures a single segment
/// - `*` matches any single segment (no capture)
/// - `**` matches everything remaining, none included. A `**` in the
///   middle is read as the end of the pattern, as in 4.5;
///   [`AppConfig::warnings`] warns about it
/// - `{session}` is reserved: it's substituted before matching
pub fn match_address<'a>(pattern: &'a str, address: &'a str) -> Option<HashMap<&'a str, &'a str>> {
    let pat_segments: Vec<&str> = pattern.split('/').collect();
    let addr_segments: Vec<&str> = address.split('/').collect();

    let mut captures: HashMap<&str, &str> = HashMap::new();
    let mut pi = 0;
    let mut ai = 0;

    while pi < pat_segments.len() && ai < addr_segments.len() {
        let ps = pat_segments[pi];

        if ps == "**" {
            // ** matches everything remaining: collect the rest
            // Join remaining address segments
            // We need to return the rest as a single capture if needed
            return Some(captures);
        } else if ps.starts_with('{') && ps.ends_with('}') {
            let name = &ps[1..ps.len() - 1];
            captures.insert(name, addr_segments[ai]);
            pi += 1;
            ai += 1;
        } else if ps == "*" {
            // Single wildcard, matches any single segment (no capture)
            pi += 1;
            ai += 1;
        } else if ps == addr_segments[ai] {
            pi += 1;
            ai += 1;
        } else {
            return None;
        }
    }

    // Handle trailing ** in pattern
    if pi < pat_segments.len() && pat_segments[pi] == "**" {
        return Some(captures);
    }

    // Both must be exhausted for an exact match
    if pi == pat_segments.len() && ai == addr_segments.len() {
        Some(captures)
    } else {
        None
    }
}

/// Substitute captures and `{session}` into a template string.
///
/// Safety: `{session}` is replaced first, then named captures. This is safe because
/// `is_valid_user_id()` in auth.rs rejects user IDs containing `{` or `}`, preventing
/// double-substitution injection (e.g. a session_id of `{roomId}` expanding to a capture).
fn substitute(template: &str, captures: &HashMap<&str, &str>, session_id: &str) -> String {
    let mut result = template.to_string();
    result = result.replace("{session}", session_id);
    for (name, value) in captures {
        result = result.replace(&format!("{{{}}}", name), value);
    }
    result
}

/// The state address a check looks up: the address being written for the
/// lookup `{address}`, else the template with its captures filled in.
fn lookup_at(
    template: &str,
    captures: &HashMap<&str, &str>,
    session_id: &str,
    address: &str,
) -> String {
    if template == "{address}" {
        address.to_string()
    } else {
        substitute(template, captures, session_id)
    }
}

// ---------------------------------------------------------------------------
// Rule-based write validator
// ---------------------------------------------------------------------------

/// Generic rule-based write validator. Implements `WriteValidator`.
pub struct RuleWriteValidator {
    rules: Vec<WriteRule>,
}

impl RuleWriteValidator {
    pub fn new(rules: Vec<WriteRule>) -> Self {
        Self { rules }
    }
}

/// The error of a write refused because of state the writer may not see.
/// It is the same whether that state exists or not, and names no address,
/// so a refused write tells nothing about hidden state.
pub const RULE_DENIED: &str = "Not allowed by the app's write rules";

/// Why a check refused a write: what the writer is told, and the detail
/// for the operator, which may name state the writer may not see.
#[derive(Debug, Clone)]
pub(crate) struct Refusal {
    pub(crate) told: String,
    pub(crate) detail: String,
}

impl Refusal {
    /// A refusal that tells the writer all of it.
    fn plain(text: String) -> Self {
        Self {
            told: text.clone(),
            detail: text,
        }
    }
}

/// Reads the state a check looks up.
pub(crate) type Lookup<'a> = &'a dyn Fn(&str) -> Option<Value>;

/// Refuse on state: log the detail for the operator, tell the client only
/// [`RULE_DENIED`].
fn state_denied(detail: std::fmt::Arguments) -> Result<(), Refusal> {
    let detail = detail.to_string();
    tracing::debug!("write rule refused: {}", detail);
    Err(Refusal {
        told: RULE_DENIED.to_string(),
        detail,
    })
}

impl WriteValidator for RuleWriteValidator {
    fn validate_write(
        &self,
        address: &str,
        value: &Value,
        session: &Session,
        state: &RouterState,
    ) -> Result<(), String> {
        let session_id = match session.subject.as_deref() {
            Some(id) => id,
            // Open relay: nobody has an identity, so there is nothing to check.
            None if !session.authenticated => return Ok(()),
            // Authenticated by a token that names nobody (for example a
            // capability token issued without a subject). Rules decide by
            // identity, so a path a rule covers is refused.
            None => {
                return if self
                    .rules
                    .iter()
                    .any(|rule| match_address(&rule.path, address).is_some())
                {
                    Err("Writing here needs a token that names its holder".to_string())
                } else {
                    Ok(())
                };
            }
        };

        let lookup = |address: &str| state.get(address);
        for rule in &self.rules {
            if let Some(captures) = match_address(&rule.path, address) {
                // Pre-checks always run (even for null writes)
                if !rule.pre_checks.is_empty() {
                    evaluate_checks(
                        &rule.pre_checks,
                        CheckMode::All,
                        &captures,
                        session_id,
                        value,
                        &lookup,
                        address,
                    )
                    .map_err(|r| r.told)?;
                }
                // Skip main checks for null writes when allowed
                if rule.allow_null_write && matches!(value, Value::Null) {
                    return Ok(());
                }
                return evaluate_checks(
                    &rule.checks,
                    rule.mode,
                    &captures,
                    session_id,
                    value,
                    &lookup,
                    address,
                )
                .map_err(|r| r.told);
            }
        }

        // No rule matched = pass through
        Ok(())
    }
}

/// Evaluate checks within a matched rule.
fn evaluate_checks(
    checks: &[WriteCheck],
    mode: CheckMode,
    captures: &HashMap<&str, &str>,
    session_id: &str,
    value: &Value,
    state: Lookup,
    address: &str,
) -> Result<(), Refusal> {
    if checks.is_empty() {
        return Ok(());
    }

    let mut results: Vec<Result<(), Refusal>> = Vec::with_capacity(checks.len());

    for check in checks {
        let result = evaluate_single_check(check, captures, session_id, value, state, address);
        results.push(result);
    }

    match mode {
        CheckMode::All => {
            // All must pass
            for r in results {
                r?;
            }
            Ok(())
        }
        CheckMode::Any => {
            // At least one must pass
            if results.iter().any(|r| r.is_ok()) {
                Ok(())
            } else {
                // Return the first error
                results.into_iter().find(|r| r.is_err()).unwrap()
            }
        }
    }
}

/// Evaluate a single check.
pub(crate) fn evaluate_single_check(
    check: &WriteCheck,
    captures: &HashMap<&str, &str>,
    session_id: &str,
    value: &Value,
    state: Lookup,
    address: &str,
) -> Result<(), Refusal> {
    match check {
        WriteCheck::StateFieldEqualsSession {
            lookup,
            field,
            allow_if_missing,
        } => {
            let addr = lookup_at(lookup, captures, session_id, address);
            match state(&addr) {
                Some(val) => {
                    let field_val = match &val {
                        Value::Map(map) => map.get(field.as_str()).and_then(|v| v.as_str()),
                        _ => None,
                    };
                    if field_val == Some(session_id) {
                        Ok(())
                    } else {
                        state_denied(format_args!(
                            "field '{}' at '{}' does not match session identity",
                            field, addr
                        ))
                    }
                }
                None => {
                    if *allow_if_missing {
                        Ok(()) // initial creation
                    } else {
                        state_denied(format_args!("state not found at '{}'", addr))
                    }
                }
            }
        }

        WriteCheck::StateNotNull { lookup } => {
            let addr = lookup_at(lookup, captures, session_id, address);
            match state(&addr) {
                Some(Value::Null) | None => {
                    state_denied(format_args!("state is null or missing at '{}'", addr))
                }
                Some(_) => Ok(()),
            }
        }

        WriteCheck::StateNull { lookup } => {
            let addr = lookup_at(lookup, captures, session_id, address);
            match state(&addr) {
                Some(Value::Null) | None => Ok(()),
                Some(_) => state_denied(format_args!("state is set at '{}'", addr)),
            }
        }

        WriteCheck::ValueFieldEqualsSession { field, allow_null } => {
            if *allow_null && matches!(value, Value::Null) {
                return Ok(());
            }
            let field_val = match value {
                Value::Map(map) => map.get(field.as_str()).and_then(|v| v.as_str()),
                _ => None,
            };
            match field_val {
                Some(v) if v == session_id => Ok(()),
                Some(v) => Err(Refusal::plain(format!(
                    "Value field '{}' is '{}', does not match session identity '{}'",
                    field, v, session_id
                ))),
                None => Err(Refusal::plain(format!("Value must include a {} field", field))),
            }
        }

        WriteCheck::SegmentEqualsSession { segment } => {
            match captures.get(segment.as_str()) {
                Some(val) if *val == session_id => Ok(()),
                Some(val) => Err(Refusal::plain(format!(
                    "Path segment '{}' is '{}', does not match session identity '{}'",
                    segment, val, session_id
                ))),
                None => Err(Refusal::plain(format!("Path segment '{}' not found in pattern", segment))),
            }
        }

        WriteCheck::SegmentNotStateField {
            segment,
            lookup,
            field,
        } => {
            let Some(val) = captures.get(segment.as_str()) else {
                return Err(Refusal::plain(format!("Path segment '{}' not found in pattern", segment)));
            };
            let addr = lookup_at(lookup, captures, session_id, address);
            let stored = match state(&addr) {
                Some(Value::Map(map)) => map.get(field.as_str()).and_then(|v| v.as_str().map(String::from)),
                _ => None,
            };
            if stored.as_deref() == Some(*val) {
                state_denied(format_args!(
                    "path segment '{}' equals field '{}' at '{}'",
                    segment, field, addr
                ))
            } else {
                Ok(())
            }
        }

        WriteCheck::EitherStateNotNull { lookup_a, lookup_b } => {
            let addr_a = lookup_at(lookup_a, captures, session_id, address);
            let addr_b = lookup_at(lookup_b, captures, session_id, address);
            let a_ok = matches!(state(&addr_a), Some(v) if !matches!(v, Value::Null));
            let b_ok = matches!(state(&addr_b), Some(v) if !matches!(v, Value::Null));
            if a_ok || b_ok {
                Ok(())
            } else {
                state_denied(format_args!(
                    "neither '{}' nor '{}' exists in state",
                    addr_a, addr_b
                ))
            }
        }

        WriteCheck::RequireValueField { field } => {
            let field_val = match value {
                Value::Map(map) => map.get(field.as_str()).and_then(|v| v.as_str()),
                _ => None,
            };
            match field_val {
                Some(_) => Ok(()),
                None => Err(Refusal::plain(format!("Value must include a {} field", field))),
            }
        }

        WriteCheck::RejectUnlessPathMatches { pattern, message } => {
            if match_address(pattern, address).is_some() {
                Ok(())
            } else {
                Err(Refusal::plain(message.clone()))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_match_exact() {
        let captures = match_address("/chat/room/abc/meta", "/chat/room/abc/meta");
        assert!(captures.is_some());
        assert!(captures.unwrap().is_empty());
    }

    #[test]
    fn test_match_named_capture() {
        let captures = match_address("/chat/room/{roomId}/meta", "/chat/room/abc123/meta");
        assert!(captures.is_some());
        let c = captures.unwrap();
        assert_eq!(c.get("roomId"), Some(&"abc123"));
    }

    #[test]
    fn test_match_multiple_captures() {
        let captures = match_address(
            "/chat/room/{roomId}/admin/{targetId}",
            "/chat/room/r1/admin/user1",
        );
        assert!(captures.is_some());
        let c = captures.unwrap();
        assert_eq!(c.get("roomId"), Some(&"r1"));
        assert_eq!(c.get("targetId"), Some(&"user1"));
    }

    #[test]
    fn test_match_wildcard_star() {
        assert!(match_address("/chat/room/*/meta", "/chat/room/abc/meta").is_some());
        assert!(match_address("/chat/room/*/meta", "/chat/room/xyz/meta").is_some());
    }

    #[test]
    fn test_match_double_star() {
        assert!(match_address("/chat/room/**", "/chat/room/r1/messages").is_some());
        assert!(match_address("/chat/room/**", "/chat/room/r1/admin/u1").is_some());
        assert!(match_address("/chat/**", "/chat/user/alice/profile").is_some());
    }

    #[test]
    fn test_no_match() {
        assert!(match_address("/chat/room/{roomId}/meta", "/chat/user/alice/profile").is_none());
        assert!(match_address("/chat/room/{roomId}/meta", "/chat/room/abc/admin/u1").is_none());
    }

    #[test]
    fn test_substitute() {
        let mut captures = HashMap::new();
        captures.insert("roomId", "r1");
        captures.insert("targetId", "bob");
        let result = substitute("/chat/room/{roomId}/admin/{session}", &captures, "alice");
        assert_eq!(result, "/chat/room/r1/admin/alice");
    }

    #[test]
    fn test_substitute_either() {
        let mut captures = HashMap::new();
        captures.insert("targetId", "bob");
        let result = substitute(
            "/chat/user/{session}/friends/{targetId}",
            &captures,
            "alice",
        );
        assert_eq!(result, "/chat/user/alice/friends/bob");
    }
}
