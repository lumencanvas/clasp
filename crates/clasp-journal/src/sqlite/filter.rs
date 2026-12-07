//! A CLASP pattern as a SQL filter on `journal_entries.address`.
//!
//! The SQL selects exactly the addresses [`glob_match`] accepts, or, for a
//! [`PatternFilter::Complex`] pattern, every row, which is then filtered in
//! Rust. LIKE is not used: SQLite's LIKE ignores ASCII case and reads `_`
//! and `%` in the address as wildcards, so `/team_a/**` selected
//! `/TEAMxA/secret`. A prefix is a byte range instead: exact, case
//! sensitive, and served by the address index.
//!
//! [`glob_match`]: clasp_core::address::glob_match

use rusqlite::types::ToSql;

/// How the address column is filtered for a pattern.
#[derive(Debug, PartialEq)]
pub(super) enum PatternFilter {
    /// No glob characters: the one address.
    Exact(String),
    /// `<prefix>**`: every address under the prefix, which ends with `/`.
    Prefix(String),
    /// `<prefix>*`: addresses under the prefix with no further `/`.
    PrefixOneLevel(String),
    /// `/**` or `**`: every address.
    MatchAll,
    /// Anything else: every address, filtered with glob_match.
    Complex,
}

/// What glob_match treats specially; `\\` escapes the next character.
const GLOB: [char; 5] = ['*', '?', '[', '{', '\\'];

impl PatternFilter {
    pub(super) fn new(pattern: &str) -> Self {
        if pattern == "/**" || pattern == "**" {
            return Self::MatchAll;
        }
        if !pattern.contains(GLOB) {
            return Self::Exact(pattern.to_string());
        }
        let Some((prefix, last)) = pattern.rsplit_once('/') else {
            return Self::Complex;
        };
        if prefix.contains(GLOB) {
            return Self::Complex;
        }
        let prefix = format!("{prefix}/");
        match last {
            "**" => Self::Prefix(prefix),
            "*" => Self::PrefixOneLevel(prefix),
            _ => Self::Complex,
        }
    }

    /// Whether the SQL selects more than the pattern matches, so rows need
    /// glob_match, and a limit applies only after it.
    pub(super) fn needs_rust_filter(&self) -> bool {
        matches!(self, Self::Complex)
    }

    /// Append this filter to `sql` (after a `WHERE`) and its values to
    /// `params`.
    pub(super) fn push_sql(&self, sql: &mut String, params: &mut Vec<Box<dyn ToSql>>) {
        match self {
            Self::Exact(address) => {
                params.push(Box::new(address.clone()));
                sql.push_str(&format!(" AND address = ?{}", params.len()));
            }
            Self::Prefix(prefix) => {
                push_prefix(sql, params, prefix);
            }
            Self::PrefixOneLevel(prefix) => {
                let at = push_prefix(sql, params, prefix);
                sql.push_str(&format!(
                    " AND instr(substr(address, length(?{at}) + 1), '/') = 0"
                ));
            }
            Self::MatchAll | Self::Complex => {}
        }
    }
}

/// Filter to addresses that start with `prefix`, which ends with `/`: those
/// from `prefix` up to, not including, `prefix` with that `/` made `0`, the
/// next byte. Returns the parameter number of `prefix`.
fn push_prefix(sql: &mut String, params: &mut Vec<Box<dyn ToSql>>, prefix: &str) -> usize {
    debug_assert!(prefix.ends_with('/'));
    let end = format!("{}0", &prefix[..prefix.len() - 1]);
    params.push(Box::new(prefix.to_string()));
    let at = params.len();
    params.push(Box::new(end));
    sql.push_str(&format!(" AND address >= ?{at} AND address < ?{}", at + 1));
    at
}

#[cfg(test)]
mod tests {
    use super::PatternFilter::{self, *};

    #[test]
    fn a_pattern_maps_to_the_narrowest_filter_that_is_exact() {
        for (pattern, filter) in [
            ("/sensors/temp", Exact("/sensors/temp".to_string())),
            ("/sensors/**", Prefix("/sensors/".to_string())),
            ("/sensors/*", PrefixOneLevel("/sensors/".to_string())),
            ("/*", PrefixOneLevel("/".to_string())),
            ("/**", MatchAll),
            ("/sensors/*/temp", Complex),
            ("/sensors/t*", Complex),
            ("/sensors/x**", Complex),
            ("/sensors?/**", Complex),
            ("/a/[bc]", Complex),
            ("/a/{b,c}", Complex),
            ("/a\\*b", Complex),
        ] {
            assert_eq!(PatternFilter::new(pattern), filter, "{pattern}");
        }
    }
}
