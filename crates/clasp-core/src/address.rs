//! Address parsing and pattern matching
//!
//! Clasp addresses follow this format:
//! ```text
//! /namespace/category/instance/property
//! /lumen/scene/0/layer/3/opacity
//! /midi/launchpad/cc/74
//! ```
//!
//! Wildcards (for subscriptions):
//! - `*` matches one segment
//! - `**` matches any number of segments

use crate::{Error, Result};

/// A parsed Clasp address
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Address {
    raw: String,
    segments: Vec<String>,
}

impl Address {
    /// Parse an address string
    pub fn parse(s: &str) -> Result<Self> {
        if s.is_empty() {
            return Err(Error::InvalidAddress("empty address".to_string()));
        }

        let Some(rest) = s.strip_prefix('/') else {
            return Err(Error::InvalidAddress(format!(
                "address must start with '/': {}",
                s
            )));
        };

        let segments: Vec<String> = rest.split('/').map(|s| s.to_string()).collect();

        // Validate segments
        for (i, seg) in segments.iter().enumerate() {
            if seg.is_empty() && i < segments.len() - 1 {
                return Err(Error::InvalidAddress(format!(
                    "empty segment in address: {}",
                    s
                )));
            }
        }

        Ok(Self {
            raw: s.to_string(),
            segments,
        })
    }

    /// Get the raw address string
    pub fn as_str(&self) -> &str {
        &self.raw
    }

    /// Get the address segments
    pub fn segments(&self) -> &[String] {
        &self.segments
    }

    /// Get the namespace (first segment)
    pub fn namespace(&self) -> Option<&str> {
        self.segments.first().map(|s| s.as_str())
    }

    /// Get the last segment (usually the property name)
    pub fn property(&self) -> Option<&str> {
        self.segments.last().map(|s| s.as_str())
    }

    /// Check if this address contains wildcards
    /// Detects: standalone `*` or `**`, and embedded wildcards like `zone5*`
    pub fn is_pattern(&self) -> bool {
        self.segments.iter().any(|s| s.contains('*'))
    }

    /// Check if this address matches a pattern
    pub fn matches(&self, pattern: &Address) -> bool {
        match_segments(&self.segments, &pattern.segments)
    }
}

impl std::fmt::Display for Address {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.raw)
    }
}

impl TryFrom<&str> for Address {
    type Error = Error;

    fn try_from(s: &str) -> Result<Self> {
        Address::parse(s)
    }
}

impl TryFrom<String> for Address {
    type Error = Error;

    fn try_from(s: String) -> Result<Self> {
        Address::parse(&s)
    }
}

/// Match address segments against pattern segments
fn match_segments(addr: &[String], pattern: &[String]) -> bool {
    let mut ai = 0;
    let mut pi = 0;

    while pi < pattern.len() {
        let pat = &pattern[pi];

        if pat == "**" {
            // ** matches zero or more segments
            if pi == pattern.len() - 1 {
                // ** at end matches everything
                return true;
            }

            // Try to match remaining pattern after **
            let next_pat = &pattern[pi + 1];
            while ai < addr.len() {
                if match_single(&addr[ai], next_pat) {
                    // Try matching rest of pattern
                    if match_segments(&addr[ai..], &pattern[pi + 1..]) {
                        return true;
                    }
                }
                ai += 1;
            }
            return false;
        } else if ai >= addr.len() || !match_single(&addr[ai], pat) {
            return false;
        }

        ai += 1;
        pi += 1;
    }

    ai == addr.len()
}

/// Match a single segment against a pattern segment
fn match_single(segment: &str, pattern: &str) -> bool {
    if pattern == "*" {
        true
    } else {
        segment == pattern
    }
}

/// A compiled pattern for efficient matching
#[derive(Debug, Clone)]
pub struct Pattern {
    address: Address,
    _regex: Option<regex_lite::Regex>,
}

impl Pattern {
    /// Compile a pattern from an address string
    pub fn compile(s: &str) -> Result<Self> {
        let address = Address::parse(s)?;

        // Build regex for efficient matching (only used for complex patterns)
        // Note: We prefer glob_match for actual matching as it handles all cases correctly
        let regex = if address.is_pattern() {
            // Build regex for potential use, but matches() uses glob_match directly
            // ** matches zero or more path segments (including slashes)
            // * matches zero or more characters within a segment
            let regex_str = s
                .replace("/**", "§§") // Temp placeholder for /**/
                .replace("/**/", "§§/") // Handle mid-pattern /**/
                .replace('*', "[^/]*") // * = zero or more non-slash chars
                .replace("§§", "(/[^/]+)*"); // ** = zero or more /segment
            let regex_str = format!("^{}$", regex_str);
            Some(
                regex_lite::Regex::new(&regex_str)
                    .map_err(|e| Error::InvalidPattern(e.to_string()))?,
            )
        } else {
            None
        };

        Ok(Self {
            address,
            _regex: regex,
        })
    }

    /// Check if an address matches this pattern
    /// Uses glob_match for consistent behavior with client-side matching
    pub fn matches(&self, addr: &str) -> bool {
        if self.address.is_pattern() {
            // Use glob_match for pattern matching (consistent with client)
            glob_match::glob_match(self.address.as_str(), addr)
        } else {
            // Exact match for non-patterns
            addr == self.address.as_str()
        }
    }

    /// Whether every address that `pattern` can match is one this pattern
    /// matches. `pattern` is a subscription pattern, or any glob that is
    /// expanded with [`glob_match`] (as a snapshot is); without glob
    /// characters it is a single address and this is [`matches`].
    ///
    /// Matching the pattern as if it were an address is not enough: a `*`
    /// here matches the literal segment `**` there, which stands for any
    /// depth. The answer errs on the side of `false`: a pattern this one does
    /// cover can be refused (one using `?`, `[...]`, `{...}`, a `**` inside
    /// a segment, or a few unusual combinations of `**`), one it does not
    /// cover never passes.
    ///
    /// [`matches`]: Self::matches
    pub fn covers(&self, pattern: &str) -> bool {
        // What glob_match treats specially; `\` escapes the next character.
        const GLOB: [char; 5] = ['*', '?', '[', '{', '\\'];
        if !pattern.contains(GLOB) {
            return self.matches(pattern);
        }
        let outer = self.address.as_str();
        if !self.address.is_pattern() {
            // An exact address covers no glob.
            return false;
        }
        if outer.contains(['?', '[', '{', '\\'])
            || pattern.contains(['?', '[', '{', '\\'])
            || has_partial_globstar(outer)
            || has_partial_globstar(pattern)
        {
            // Not compared segment by segment: `{a,b/c}` can span segments,
            // and so can a `**` inside a segment (`/a/x**` matches
            // `/a/x/y/z`). Only the same glob, or everything, covers it.
            return outer == pattern || outer == "/**";
        }
        let outer: Vec<&str> = outer.split('/').collect();
        let inner: Vec<&str> = pattern.split('/').collect();
        covers_segments(&outer, &inner)
    }

    /// Check if an Address matches this pattern
    pub fn matches_address(&self, addr: &Address) -> bool {
        self.matches(addr.as_str())
    }

    /// Get the underlying address
    pub fn address(&self) -> &Address {
        &self.address
    }
}

/// Whether a segment of `pattern` holds `**` with other characters, such as
/// `x**`: glob_match lets that cross segment boundaries.
fn has_partial_globstar(pattern: &str) -> bool {
    pattern
        .split('/')
        .any(|segment| segment.contains("**") && segment != "**")
}

/// Whether the glob `outer` covers the glob `inner`, segment by segment.
/// Both use only `*` within a segment and `**` as a whole segment.
///
/// A `**` matches zero or more segments in the middle of a pattern and one
/// or more at its end (`/a/**` matches `/a/` but not `/a`), as in
/// [`glob_match`]. Each `**` of `outer` takes a run of `inner`'s segments
/// that, at its shortest, is as long as the `**` needs.
fn covers_segments(outer: &[&str], inner: &[&str]) -> bool {
    // Fewest segments the inner segment at `j` matches.
    let least = |j: usize| -> usize {
        if inner[j] == "**" {
            usize::from(j + 1 == inner.len())
        } else {
            1
        }
    };
    // covered[i][j]: outer[i..] covers inner[j..]. Filled from the end.
    let (n, m) = (outer.len(), inner.len());
    let mut covered = vec![vec![false; m + 1]; n + 1];
    covered[n][m] = true;
    for i in (0..n).rev() {
        for j in (0..=m).rev() {
            covered[i][j] = if outer[i] == "**" {
                let needs = usize::from(i + 1 == n);
                let mut taken = 0;
                let mut any = false;
                for (k, &rest) in covered[i + 1].iter().enumerate().skip(j) {
                    if taken >= needs && rest {
                        any = true;
                        break;
                    }
                    if k < m {
                        taken += least(k);
                    }
                }
                any
            } else if j < m && inner[j] != "**" {
                // glob_match does not let a final `*` right after a `**`
                // match an empty last segment (`/a/**/*` misses `/a/`).
                let refuses_empty = i + 1 == n && i > 0 && outer[i - 1] == "**";
                let segment_covered = if inner[j].contains('*') {
                    // A wildcard segment: only `*` or the same glob covers it.
                    let may_be_empty = inner[j].chars().all(|c| c == '*');
                    (outer[i] == "*" || outer[i] == inner[j]) && !(refuses_empty && may_be_empty)
                } else {
                    match_single(inner[j], outer[i]) && !(refuses_empty && inner[j].is_empty())
                };
                segment_covered && covered[i + 1][j + 1]
            } else {
                false
            };
        }
    }
    covered[0][0]
}

// Use glob-match for simple cases
pub fn glob_match(pattern: &str, address: &str) -> bool {
    glob_match::glob_match(pattern, address)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn covers_a_narrower_pattern_and_refuses_a_wider_one() {
        let covers = |outer: &str, inner: &str| Pattern::compile(outer).unwrap().covers(inner);
        for (outer, inner) in [
            ("/a/**", "/a/**"),
            ("/a/**", "/a/b"),
            ("/a/**", "/a/*"),
            ("/a/**", "/a/*/c"),
            ("/a/**", "/a/**/c"),
            ("/a/**", "/a/b/**"),
            ("/**", "/**"),
            ("/**", "/x/{a,b}"),
            ("/a/*", "/a/*"),
            ("/a/*", "/a/b*"),
            ("/a/*", "/a/b"),
            ("/a/*/c", "/a/*/c"),
            ("/a/**/c", "/a/**/c"),
            ("/a/**/c", "/a/*/c"),
            ("/a/**/c", "/a/c"),
            ("/a/b*", "/a/b*"),
            ("/a/b*", "/a/bc"),
            ("/a/x**", "/a/x**"),
            ("/**", "/a/x**"),
        ] {
            assert!(covers(outer, inner), "{outer} should cover {inner}");
        }
        for (outer, inner) in [
            ("/a/*", "/a/**"),
            ("/a/*", "/a/*/b"),
            ("/a/*", "/*"),
            ("/a/**", "/**"),
            ("/a/**", "/*/b"),
            ("/a/**", "/a"),
            ("/a/b*", "/a/*"),
            ("/a/b*", "/a/c*"),
            ("/a/*/c", "/a/**"),
            ("/a/*/c", "/a/**/c"),
            ("/a/**/c", "/a/**"),
            ("/a/**/c", "/a/*"),
            ("/a/*/*", "/a/{b/c,d}"),
            ("/a/*", "/a/?"),
            ("/a/*", "/a/[bc]"),
            ("/a/*", "/a/\\*"),
            ("/a/b", "/a/*"),
            ("/**/b", "/**"),
            // A `**` inside a segment crosses segments in glob_match.
            ("/public/*", "/public/x**"),
            ("/a/*", "/a/**x"),
            ("/a/*", "/a/x**y"),
            ("/a/*", "/a/***"),
            ("/a/*/c", "/a/b**/c"),
            ("/a/x**", "/a/x*"),
        ] {
            assert!(!covers(outer, inner), "{outer} should not cover {inner}");
        }
    }

    /// Without glob characters the inner pattern is one address, so `covers`
    /// is `matches`.
    #[test]
    fn covers_an_address_as_matches_does() {
        for (outer, address) in [
            ("/a/**", "/a/b/c"),
            ("/a/**", "/a"),
            ("/a/*", "/a/b"),
            ("/a/*", "/a/b/c"),
            ("/a/b", "/a/b"),
            ("/a/**/c", "/a/c"),
        ] {
            let pattern = Pattern::compile(outer).unwrap();
            assert_eq!(
                pattern.covers(address),
                pattern.matches(address),
                "{outer} {address}"
            );
        }
    }

    /// Whenever `covers` says yes, every address the inner pattern matches
    /// is matched by the outer one. Checked over every address of up to four
    /// segments drawn from a small set that includes the empty segment.
    #[test]
    fn covers_never_admits_an_address_the_outer_pattern_refuses() {
        let parts = ["", "a", "b", "c", "bc", "x"];
        let mut addresses = vec![String::new()];
        let mut frontier = vec![String::new()];
        for _ in 0..4 {
            frontier = frontier
                .iter()
                .flat_map(|prefix| parts.iter().map(move |p| format!("{prefix}/{p}")))
                .collect();
            addresses.extend(frontier.iter().cloned());
        }
        addresses.retain(|a| !a.is_empty());
        let patterns = [
            "/**",
            "/a/**",
            "/a/*",
            "/a/b*",
            "/a/*/c",
            "/a/**/c",
            "/*",
            "/*/b",
            "/a/*/*",
            "/a/**/*",
            "/*/**",
            "/a/b/**",
            "/**/c",
            "/a/*/**",
            "/**/*",
            "/a/**/b/*",
            "/a/",
            "/a/b/",
            "/*/*",
            "/**/**",
            "/a/**/**",
            "/a/*/",
            "/a/**/",
            "/*/**/c",
            "/**/b/**",
            "/a/*c",
            "/*/*/*",
            "/a/b**",
            "/*/b**",
            "/a/**c",
            "/**b",
        ];
        for outer in patterns {
            let compiled = Pattern::compile(outer).unwrap();
            for inner in patterns {
                if !compiled.covers(inner) {
                    continue;
                }
                for address in &addresses {
                    if glob_match(inner, address) {
                        assert!(
                            glob_match(outer, address),
                            "{outer} covers {inner}, which matches {address}, but {outer} does not"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn test_parse_valid() {
        let addr = Address::parse("/lumen/scene/0/layer/3/opacity").unwrap();
        assert_eq!(addr.segments().len(), 6);
        assert_eq!(addr.namespace(), Some("lumen"));
        assert_eq!(addr.property(), Some("opacity"));
    }

    #[test]
    fn test_parse_invalid() {
        assert!(Address::parse("").is_err());
        assert!(Address::parse("no/leading/slash").is_err());
    }

    /// Pins existing behaviour: `parse` checks for the leading slash before it
    /// slices, so it was already safe on a multibyte first character. This is
    /// not a regression test for the `find_subscribers` panic.
    #[test]
    fn test_parse_multibyte_never_panics() {
        // No leading slash: rejected, not sliced.
        assert!(Address::parse("\u{e9}/x").is_err());
        assert!(Address::parse("\u{1F600}").is_err());
        assert!(Pattern::compile("\u{e9}/**").is_err());

        // Multibyte segments after the slash are ordinary segments.
        let addr = Address::parse("/\u{e9}/\u{65e5}\u{672c}").unwrap();
        assert_eq!(addr.segments(), ["\u{e9}", "\u{65e5}\u{672c}"]);
        let pattern = Pattern::compile("/\u{e9}/*").unwrap();
        assert!(pattern.matches("/\u{e9}/x"));
        assert!(!pattern.matches("\u{e9}/x"));
        assert!(!glob_match("/**", "\u{e9}/x"));
    }

    #[test]
    fn test_single_wildcard() {
        let pattern = Pattern::compile("/lumen/scene/*/layer/*/opacity").unwrap();

        assert!(pattern.matches("/lumen/scene/0/layer/3/opacity"));
        assert!(pattern.matches("/lumen/scene/1/layer/0/opacity"));
        assert!(!pattern.matches("/lumen/scene/0/layer/3/color"));
        assert!(!pattern.matches("/lumen/scene/opacity"));
    }

    #[test]
    fn test_double_wildcard() {
        let pattern = Pattern::compile("/lumen/**/opacity").unwrap();

        assert!(pattern.matches("/lumen/scene/0/opacity"));
        assert!(pattern.matches("/lumen/scene/0/layer/3/opacity"));
        assert!(pattern.matches("/lumen/opacity"));
        assert!(!pattern.matches("/lumen/scene/0/color"));
    }

    #[test]
    fn test_exact_match() {
        let pattern = Pattern::compile("/lumen/scene/0/opacity").unwrap();

        assert!(pattern.matches("/lumen/scene/0/opacity"));
        assert!(!pattern.matches("/lumen/scene/1/opacity"));
    }

    #[test]
    fn test_glob_match_fn() {
        assert!(glob_match("/lumen/**", "/lumen/scene/0/opacity"));
        assert!(glob_match("/lumen/*/opacity", "/lumen/scene/opacity"));
        assert!(!glob_match("/lumen/*/opacity", "/lumen/scene/0/opacity"));
    }
}
