//! Matching an address against a pattern, segment by segment, as the router
//! delivers. Used by subscriptions' snapshots, scopes, journals, rules,
//! federation namespaces and the Rust client, so all of them agree with live
//! delivery.

/// Whether `address` matches `pattern`. Both are split at `/`, and segments
/// are matched one to one, except that a `**` segment matches zero or more
/// segments in the middle of a pattern and one or more at its end. A `*`
/// segment matches any one segment. A segment with other glob characters
/// (`zone*`, `x**`, `?`, `[ab]`, `{a,b}`, `\`) matches one segment, read by
/// glob-match; any other segment matches only itself.
///
/// Linear in the common case and never worse than the product of the two
/// lengths, however many `**` the pattern has: a `**` that must take more
/// segments only ever moves the most recent one forward.
pub fn glob_match(pattern: &str, address: &str) -> bool {
    let mut p = pattern.split('/');
    let mut a = address.split('/');
    // Where to resume after the most recent middle `**`: the pattern after
    // it, and the address from the first segment it has not taken.
    let mut resume: Option<(std::str::Split<'_, char>, std::str::Split<'_, char>)> = None;
    loop {
        let mut p_next = p.clone();
        let mut a_next = a.clone();
        let matched = match p_next.next() {
            Some("**") if p_next.clone().next().is_some() => {
                p = p_next;
                resume = Some((p.clone(), a.clone()));
                continue;
            }
            // A trailing `**` takes everything left, which must be something.
            Some("**") => a_next.next().is_some(),
            Some(segment) => match a_next.next() {
                Some(address_segment) if segment_matches(segment, address_segment) => {
                    p = p_next;
                    a = a_next;
                    continue;
                }
                _ => false,
            },
            None => a_next.next().is_none(),
        };
        if matched {
            return true;
        }
        // Let the most recent middle `**` take one more segment.
        let Some((after, from)) = resume.as_mut() else {
            return false;
        };
        if from.next().is_none() {
            return false;
        }
        p = after.clone();
        a = from.clone();
    }
}

/// Whether the one pattern segment `pattern` matches the address segment
/// `segment`.
pub(super) fn segment_matches(pattern: &str, segment: &str) -> bool {
    if pattern == "*" {
        true
    } else if pattern.contains(['*', '?', '[', '{', '\\']) {
        glob_match::glob_match(pattern, segment)
    } else {
        pattern == segment
    }
}

#[cfg(test)]
mod tests {
    use super::glob_match;

    /// The rule spelled out over segment lists, by plain recursion.
    fn reference(pattern: &[&str], address: &[&str]) -> bool {
        match pattern.split_first() {
            None => address.is_empty(),
            Some((&"**", [])) => !address.is_empty(),
            Some((&"**", rest)) => (0..=address.len()).any(|k| reference(rest, &address[k..])),
            Some((head, rest)) => match address.split_first() {
                Some((a, tail)) => super::segment_matches(head, a) && reference(rest, tail),
                None => false,
            },
        }
    }

    fn sequences<'a>(alphabet: &[&'a str], max: usize) -> Vec<Vec<&'a str>> {
        let mut all = Vec::new();
        let mut level: Vec<Vec<&str>> = vec![Vec::new()];
        for _ in 0..max {
            level = level
                .iter()
                .flat_map(|prefix| {
                    alphabet.iter().map(move |segment| {
                        let mut next = prefix.clone();
                        next.push(*segment);
                        next
                    })
                })
                .collect();
            all.extend(level.iter().cloned());
        }
        all
    }

    #[test]
    fn matches_the_reference_on_every_short_pattern_and_address() {
        let patterns = sequences(&["a", "*", "**", "b*"], 4);
        let addresses: Vec<(Vec<&str>, String)> = sequences(&["a", "b", "bc", ""], 4)
            .into_iter()
            .map(|address| {
                let path = format!("/{}", address.join("/"));
                (address, path)
            })
            .collect();
        for pattern in &patterns {
            let p = format!("/{}", pattern.join("/"));
            for (address, a) in &addresses {
                assert_eq!(glob_match(&p, a), reference(pattern, address), "{p} {a}");
            }
        }
    }

    #[test]
    fn follows_the_router() {
        for (pattern, address, want) in [
            ("/lights/**", "/lights", false),
            ("/lights/**", "/lights/a/b", true),
            ("/lumen/**/opacity", "/lumen/opacity", true),
            ("/**/a/*", "/a/a/a", true),
            ("/x/**/a/*", "/x/a/a/a", true),
            ("/**/*/*", "/a/b", true),
            ("/public/x**", "/public/x/secret", false),
            ("/public/x**", "/public/xyz", true),
            ("/zone5*/level", "/zone5/level", true),
            ("/a/{b,c}", "/a/c", true),
            ("/a/b?", "/a/bc", true),
            ("**", "/a/b", true),
            ("/a", "/a", true),
            ("/a", "/a/b", false),
        ] {
            assert_eq!(glob_match(pattern, address), want, "{pattern} {address}");
        }
    }

    /// Many `**` against a long address that almost matches: exponential
    /// backtracking would not finish.
    #[test]
    fn many_doublestars_stay_fast() {
        let pattern = format!("{}/b", "/**/a".repeat(20));
        let address = format!("{}/c", "/a".repeat(200));
        let start = std::time::Instant::now();
        assert!(!glob_match(&pattern, &address));
        assert!(start.elapsed() < std::time::Duration::from_secs(1));
    }
}
