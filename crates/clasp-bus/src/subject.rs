//! Mapping between CLASP addresses and NATS subjects.
//!
//! CLASP and NATS both have hierarchical, wildcard-capable names, but their
//! grammars do not line up one to one:
//!
//! - CLASP `*` matches exactly one segment; NATS `*` matches exactly one token.
//!   These map directly.
//! - CLASP `**` matches ZERO or more segments and may appear mid-pattern; NATS
//!   `>` matches ONE or more trailing tokens and is valid only at the end. So a
//!   trailing CLASP `**` needs both the `prefix` (zero case) and `prefix.>`
//!   (one-or-more case), and a mid-pattern `**` has no NATS equivalent at all.
//! - CLASP segments are arbitrary strings split on `/` and may contain `.`,
//!   spaces, or literal `*`/`>`; NATS tokens are `.`-delimited and treat
//!   `.`/`*`/`>`/space specially.
//! - CLASP allows embedded, partial-segment wildcards (`zone5*`); NATS has no
//!   partial-token wildcard.
//!
//! The strategy: encode every literal segment into a safe NATS token, and map a
//! subscription pattern to the NARROWEST set of NATS subjects that is a
//! SUPERSET of the CLASP pattern's matches. When NATS cannot express the
//! pattern exactly (mid-pattern `**`, embedded wildcards), the mapping widens
//! the subscription and reports `needs_local_filter`, so the receiving pod runs
//! its existing local trie to filter the surplus precisely. A superset is the
//! safe direction: a pod may receive a few signals it must drop, but never
//! misses one it should deliver.

use clasp_core::address::Address;

/// Default NATS subject root token that namespaces all CLASP traffic on a
/// shared NATS server. A CLASP address `/a/b` maps under `clasp.a.b`.
pub const DEFAULT_SUBJECT_ROOT: &str = "clasp";

const HEX: &[u8; 16] = b"0123456789ABCDEF";

/// Encode a single CLASP segment into one NATS-safe token.
///
/// Bytes outside `[A-Za-z0-9_-]` are percent-escaped (`%XX`, uppercase hex), so
/// the result never contains a NATS-special character (`.`, `*`, `>`, space).
/// The empty segment encodes to `%` (never produced for a non-empty segment,
/// whose escapes are always `%XX`), keeping the encoding reversible and the
/// token non-empty.
pub fn encode_segment(seg: &str) -> String {
    if seg.is_empty() {
        return "%".to_string();
    }
    let mut out = String::with_capacity(seg.len());
    for &b in seg.as_bytes() {
        if b.is_ascii_alphanumeric() || b == b'_' || b == b'-' {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0f) as usize] as char);
        }
    }
    out
}

/// Reverse [`encode_segment`]. Returns `None` on a malformed token (a `%` not
/// followed by two hex digits, or invalid UTF-8).
pub fn decode_segment(token: &str) -> Option<String> {
    if token == "%" {
        return Some(String::new());
    }
    let bytes = token.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return None;
            }
            let hi = hex_val(bytes[i + 1])?;
            let lo = hex_val(bytes[i + 2])?;
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'A'..=b'F' => Some(b - b'A' + 10),
        b'a'..=b'f' => Some(b - b'a' + 10),
        _ => None,
    }
}

/// The NATS subject a concrete (wildcard-free) CLASP address publishes to.
///
/// Wildcard characters in segments are encoded literally, so this is only
/// meaningful for concrete addresses; publishing is never done to a pattern.
pub fn publish_subject(root: &str, address: &Address) -> String {
    let mut s = String::from(root);
    for seg in address.segments() {
        s.push('.');
        s.push_str(&encode_segment(seg));
    }
    s
}

/// The NATS subscription(s) that cover a CLASP subscription pattern.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubjectInterest {
    /// One or more NATS subscription subjects whose union is a superset of the
    /// CLASP pattern's matches. Subscribe to all of them.
    pub subjects: Vec<String>,
    /// Whether the subjects match strictly more than the CLASP pattern, so the
    /// receiver must still filter with its local trie. `false` means the NATS
    /// subjects match exactly the pattern's address set.
    pub needs_local_filter: bool,
}

/// Map a CLASP subscription pattern to the NATS subscription(s) covering it.
///
/// The returned subjects' union always matches every address the CLASP pattern
/// matches (a superset); `needs_local_filter` is set when it may also match
/// addresses the pattern does not, so the caller re-checks with its local trie.
pub fn subscribe_interest(root: &str, pattern: &Address) -> SubjectInterest {
    let segs = pattern.segments();
    let mut tokens: Vec<String> = Vec::with_capacity(segs.len() + 1);
    tokens.push(root.to_string());
    let mut needs_local_filter = false;

    for (i, seg) in segs.iter().enumerate() {
        if seg == "**" {
            // Each `**` (and every further `**`) can match zero segments, so the
            // remaining pattern matches zero-or-more segments exactly when every
            // segment from here on is `**`. In that case the bare prefix (zero
            // trailing segments) is itself a match, like a plain trailing `**`.
            let mut with_gt = tokens.clone();
            with_gt.push(">".to_string());
            if segs[i..].iter().all(|s| s == "**") {
                // NATS `>` covers one-or-more; add the bare prefix for the zero
                // case (skipped when the prefix is just the root, since every
                // address has at least one segment). This is an exact cover.
                let mut subjects = vec![with_gt.join(".")];
                if tokens.len() > 1 {
                    subjects.push(tokens.join("."));
                }
                return SubjectInterest {
                    subjects,
                    needs_local_filter,
                };
            }
            // A required segment (`*`, literal, or partial) follows the `**`, so
            // any match has at least one segment past the prefix and `prefix.>`
            // covers it. NATS cannot express the mid-pattern `**` exactly, so
            // this is a superset filtered locally.
            return SubjectInterest {
                subjects: vec![with_gt.join(".")],
                needs_local_filter: true,
            };
        } else if seg == "*" {
            tokens.push("*".to_string());
        } else if seg.contains('*') {
            // Embedded/partial wildcard within one segment: NATS has no
            // partial-token wildcard, so widen to a single-token wildcard
            // (a superset over one token) and filter locally.
            tokens.push("*".to_string());
            needs_local_filter = true;
        } else {
            tokens.push(encode_segment(seg));
        }
    }

    SubjectInterest {
        subjects: vec![tokens.join(".")],
        needs_local_filter,
    }
}

/// The CLASP pattern matching exactly the addresses a NATS subject from
/// [`publish_subject`] or [`subscribe_interest`] covers: `*` stays `*`, `>`
/// becomes `**`, and every other token is decoded back to its segment.
///
/// Returns `None` for a subject that is not under `root`, has no token past
/// it, or has a token that does not decode.
pub fn subject_pattern(root: &str, subject: &str) -> Option<String> {
    let rest = subject.strip_prefix(root)?.strip_prefix('.')?;
    let mut pattern = String::with_capacity(rest.len() + 1);
    for token in rest.split('.') {
        pattern.push('/');
        match token {
            "*" => pattern.push('*'),
            ">" => pattern.push_str("**"),
            literal => pattern.push_str(&decode_segment(literal)?),
        }
    }
    Some(pattern)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every subject `subscribe_interest` produces maps back to a pattern
    /// whose subjects include it, so a request built from a subject asks for
    /// everything the subject delivers.
    #[test]
    fn subject_pattern_inverts_the_subject_mapping() {
        for (subject, pattern) in [
            ("clasp.room.*", "/room/*"),
            ("clasp.room.>", "/room/**"),
            ("clasp.room", "/room"),
            ("clasp.>", "/**"),
            ("clasp.a%2Eb.c", "/a.b/c"),
        ] {
            assert_eq!(subject_pattern("clasp", subject).as_deref(), Some(pattern));
        }
        for p in [
            "/room/*",
            "/room/**",
            "/a/**/b",
            "/a/x*/c",
            "/**",
            "/lights/1",
        ] {
            for subject in subscribe_interest("clasp", &addr(p)).subjects {
                let back = subject_pattern("clasp", &subject).unwrap();
                assert!(
                    subscribe_interest("clasp", &addr(&back))
                        .subjects
                        .contains(&subject),
                    "{p} -> {subject} -> {back}"
                );
            }
        }
        for not in ["clasp", "claspx.a", "other.a", "clasp.%zz"] {
            assert_eq!(subject_pattern("clasp", not), None, "{not}");
        }
    }

    fn addr(s: &str) -> Address {
        Address::parse(s).unwrap()
    }

    /// Minimal NATS subject matcher for verifying the superset property:
    /// `*` matches exactly one token, `>` matches one or more trailing tokens.
    fn nats_matches(subscription: &str, subject: &str) -> bool {
        let sub: Vec<&str> = subscription.split('.').collect();
        let subj: Vec<&str> = subject.split('.').collect();
        let mut i = 0;
        while i < sub.len() {
            if sub[i] == ">" {
                return subj.len() > i; // one or more trailing tokens
            }
            if i >= subj.len() {
                return false;
            }
            if sub[i] != "*" && sub[i] != subj[i] {
                return false;
            }
            i += 1;
        }
        i == subj.len()
    }

    fn any_subject_matches(interest: &SubjectInterest, subject: &str) -> bool {
        interest.subjects.iter().any(|s| nats_matches(s, subject))
    }

    #[test]
    fn encode_roundtrip() {
        for seg in ["", "osc1", "cc.74", "zone 5", "a*b", "x>y", "100%", "_-_"] {
            let enc = encode_segment(seg);
            assert!(!enc.contains('.'), "{seg:?} -> {enc:?} contains a dot");
            assert!(!enc.contains(' '), "{seg:?} -> {enc:?} contains a space");
            assert!(!enc.is_empty(), "{seg:?} encoded to empty");
            assert_eq!(decode_segment(&enc).as_deref(), Some(seg));
        }
    }

    #[test]
    fn publish_subject_encodes_specials() {
        assert_eq!(
            publish_subject("clasp", &addr("/lumen/scene/0/opacity")),
            "clasp.lumen.scene.0.opacity"
        );
        // A dot inside a segment must not split into extra NATS tokens.
        assert_eq!(
            publish_subject("clasp", &addr("/midi/cc.74")),
            "clasp.midi.cc%2E74"
        );
    }

    #[test]
    fn single_wildcard_maps_exactly() {
        let i = subscribe_interest("clasp", &addr("/lumen/scene/*/opacity"));
        assert_eq!(i.subjects, ["clasp.lumen.scene.*.opacity"]);
        assert!(!i.needs_local_filter);
    }

    #[test]
    fn trailing_doublestar_covers_zero_and_more() {
        let i = subscribe_interest("clasp", &addr("/lumen/**"));
        assert_eq!(i.subjects, ["clasp.lumen.>", "clasp.lumen"]);
        assert!(!i.needs_local_filter);
    }

    #[test]
    fn root_doublestar_is_catch_all() {
        let i = subscribe_interest("clasp", &addr("/**"));
        assert_eq!(i.subjects, ["clasp.>"]);
        assert!(!i.needs_local_filter);
    }

    #[test]
    fn mid_doublestar_widens_and_filters() {
        let i = subscribe_interest("clasp", &addr("/lumen/**/opacity"));
        assert_eq!(i.subjects, ["clasp.lumen.>"]);
        assert!(i.needs_local_filter);
    }

    #[test]
    fn embedded_wildcard_widens_and_filters() {
        let i = subscribe_interest("clasp", &addr("/zone5*/level"));
        assert_eq!(i.subjects, ["clasp.*.level"]);
        assert!(i.needs_local_filter);
    }

    #[test]
    fn exact_pattern_needs_no_filter() {
        let i = subscribe_interest("clasp", &addr("/a/b/c"));
        assert_eq!(i.subjects, ["clasp.a.b.c"]);
        assert!(!i.needs_local_filter);
    }

    /// Reference matcher modeling the router's authoritative delivery matcher
    /// (`SubscriptionManager`'s segment trie + `glob_match` for partial
    /// wildcards), NOT `Address::matches`: `*` matches exactly one segment, `**`
    /// matches zero or more segments (including consecutive `**`), an embedded
    /// `*` is a within-segment glob, and a literal is exact.
    fn router_matches(pat: &[&str], addr: &[&str]) -> bool {
        match pat.split_first() {
            None => addr.is_empty(),
            Some((&"**", rest)) => (0..=addr.len()).any(|k| router_matches(rest, &addr[k..])),
            Some((&"*", rest)) => !addr.is_empty() && router_matches(rest, &addr[1..]),
            Some((p, rest)) if p.contains('*') => {
                !addr.is_empty()
                    && glob_seg(p.as_bytes(), addr[0].as_bytes())
                    && router_matches(rest, &addr[1..])
            }
            Some((p, rest)) => {
                !addr.is_empty() && *p == addr[0] && router_matches(rest, &addr[1..])
            }
        }
    }

    /// Within-segment glob where `*` matches zero or more characters.
    fn glob_seg(pat: &[u8], seg: &[u8]) -> bool {
        match pat.split_first() {
            None => seg.is_empty(),
            Some((b'*', rest)) => (0..=seg.len()).any(|k| glob_seg(rest, &seg[k..])),
            Some((&c, rest)) => !seg.is_empty() && seg[0] == c && glob_seg(rest, &seg[1..]),
        }
    }

    fn segs(s: &str) -> Vec<String> {
        addr(s).segments().to_vec()
    }

    /// The core safety property: for every pattern, every address the router's
    /// matcher would deliver must be covered by at least one mapped NATS subject
    /// (no missed cross-pod deliveries). When `needs_local_filter` is false, the
    /// mapping must also be exact (no surplus).
    #[test]
    fn subjects_are_a_superset_of_router_matches() {
        let patterns = [
            "/lumen/scene/*/opacity",
            "/lumen/**",
            "/**",
            "/lumen/**/opacity",
            "/zone5*/level",
            "/a/b/c",
            "/midi/*/cc/*",
            // Consecutive globstars: the tail matches zero, so the bare prefix
            // must be covered (regression for the missed-delivery blocker).
            "/a/**/**",
            "/a/b/**/**",
            "/*/**/**",
            "/a/**/b/**",
        ];
        let addresses = [
            "/a",
            "/b",
            "/lumen",
            "/lumen/opacity",
            "/lumen/scene/0/opacity",
            "/lumen/scene/0/color",
            "/lumen/a/b/c/opacity",
            "/zone5/level",
            "/zone51/level",
            "/zone/level",
            "/a/b",
            "/a/b/c",
            "/a/b/c/d",
            "/a/b/x",
            "/midi/dev/cc/74",
        ];

        for p in patterns {
            let pat = addr(p);
            let interest = subscribe_interest("clasp", &pat);
            let pat_segs = segs(p);
            let pat_refs: Vec<&str> = pat_segs.iter().map(|s| s.as_str()).collect();
            for a in addresses {
                let addr_segs = segs(a);
                let addr_refs: Vec<&str> = addr_segs.iter().map(|s| s.as_str()).collect();
                let router_hit = router_matches(&pat_refs, &addr_refs);
                let subj = publish_subject("clasp", &addr(a));
                let nats_hit = any_subject_matches(&interest, &subj);
                if router_hit {
                    assert!(
                        nats_hit,
                        "pattern {p} delivers to {a} but no NATS subject in {:?} matches {subj}",
                        interest.subjects
                    );
                }
                if !interest.needs_local_filter {
                    assert_eq!(
                        router_hit, nats_hit,
                        "exact mapping mismatch: pattern {p} vs {a} (subject {subj})"
                    );
                }
            }
        }
    }
}
