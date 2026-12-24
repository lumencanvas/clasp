//! Subscription pattern matching, allocation free, as the CLASP router
//! delivers: `*` is one segment, and `**` is zero or more segments in the
//! middle of a pattern and one or more at its end. Other segments match
//! literally; a segment glob such as `zone*` is not supported here.

/// Whether `address` matches `pattern`. Empty segments are ignored.
pub fn matches(pattern: &str, address: &str) -> bool {
    segments_match(segments(pattern), segments(address))
}

fn segments(path: &str) -> impl Iterator<Item = &str> + Clone {
    path.split('/').filter(|segment| !segment.is_empty())
}

fn segments_match<'a>(
    mut pattern: impl Iterator<Item = &'a str> + Clone,
    mut address: impl Iterator<Item = &'a str> + Clone,
) -> bool {
    loop {
        match pattern.next() {
            None => return address.next().is_none(),
            Some("**") => {
                if pattern.clone().next().is_none() {
                    return address.next().is_some();
                }
                // Try the rest of the pattern after each segment `**` takes.
                loop {
                    if segments_match(pattern.clone(), address.clone()) {
                        return true;
                    }
                    if address.next().is_none() {
                        return false;
                    }
                }
            }
            Some(segment) => match address.next() {
                Some(a) if segment == "*" || segment == a => {}
                _ => return false,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::matches;
    extern crate std;
    use std::string::String;
    use std::vec::Vec;

    /// The rule spelled out over segment lists.
    fn reference(pattern: &[&str], address: &[&str]) -> bool {
        match pattern.split_first() {
            None => address.is_empty(),
            Some((&"**", [])) => !address.is_empty(),
            Some((&"**", rest)) => (0..=address.len()).any(|k| reference(rest, &address[k..])),
            Some((head, rest)) => match address.split_first() {
                Some((a, tail)) => (*head == "*" || head == a) && reference(rest, tail),
                None => false,
            },
        }
    }

    fn sequences<'a>(alphabet: &[&'a str], max: usize) -> Vec<Vec<&'a str>> {
        let mut all = Vec::new();
        let mut level: Vec<Vec<&str>> = std::vec![Vec::new()];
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

    fn path(segments: &[&str]) -> String {
        segments.iter().map(|s| std::format!("/{s}")).collect()
    }

    #[test]
    fn matches_the_router_on_every_short_pattern_and_address() {
        for pattern in sequences(&["a", "b", "*", "**"], 4) {
            for address in sequences(&["a", "b", "c"], 4) {
                assert_eq!(
                    matches(&path(&pattern), &path(&address)),
                    reference(&pattern, &address),
                    "{} {}",
                    path(&pattern),
                    path(&address)
                );
            }
        }
    }

    #[test]
    fn a_trailing_doublestar_needs_a_segment_and_a_middle_one_does_not() {
        assert!(!matches("/light/**", "/light"));
        assert!(matches("/light/**", "/light/zone/1"));
        assert!(matches("/a/**/b", "/a/b"));
        assert!(matches("/a/**/b/c", "/a/b/x/b/c"));
        assert!(!matches("/a/**/b", "/a/x/c"));
    }
}
