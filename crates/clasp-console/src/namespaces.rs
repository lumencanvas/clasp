//! The namespaces a developer works in: address prefixes such as `/myapp`,
//! each standing for itself and everything under it. A developer sees,
//! taps and changes values only inside them.

use clasp_core::address::{Address, Pattern};

/// Namespaces a person may hold at most.
const MOST: usize = 20;
/// The longest namespace.
const LONGEST: usize = 200;

/// A namespace as typed (`/myapp`, `/myapp/`, `/myapp/**`) in the form it
/// is kept: no trailing slash, no wildcards, at least one segment.
pub fn normalize(text: &str) -> Result<String, String> {
    let trimmed = text.trim();
    let bare = trimmed
        .strip_suffix("/**")
        .unwrap_or(trimmed)
        .trim_end_matches('/');
    if bare.is_empty() || !bare.starts_with('/') {
        return Err(format!(
            "{trimmed:?} is not a namespace: write one such as /myapp."
        ));
    }
    if bare.len() > LONGEST {
        return Err(format!("A namespace has at most {LONGEST} characters."));
    }
    if bare.contains(['*', '?', '[', ']', '{', '}', '\\', '#', '+']) {
        return Err(format!(
            "{bare} has a wildcard: a namespace is a plain address, and everything under it is included."
        ));
    }
    if bare.split('/').skip(1).any(str::is_empty) {
        return Err(format!("{bare} has an empty segment."));
    }
    let address = Address::parse(bare).map_err(|e| format!("{bare}: {e}"))?;
    Ok(address.as_str().to_string())
}

/// A list of namespaces, each normalized, without repeats.
pub fn parse(list: &[String]) -> Result<Vec<String>, String> {
    let mut out: Vec<String> = Vec::new();
    for text in list.iter().filter(|t| !t.trim().is_empty()) {
        let ns = normalize(text)?;
        if !out.contains(&ns) {
            out.push(ns);
        }
    }
    // One inside another adds nothing, and would list its values twice.
    let all = out.clone();
    out.retain(|ns| {
        !all.iter()
            .any(|other| other != ns && holds(std::slice::from_ref(other), ns))
    });
    if out.len() > MOST {
        return Err(format!("A person works in at most {MOST} namespaces."));
    }
    Ok(out)
}

/// Whether `address` is inside one of `namespaces`.
pub fn holds(namespaces: &[String], address: &str) -> bool {
    let Ok(address) = Address::parse(address) else {
        return false;
    };
    let address = address.as_str();
    namespaces.iter().any(|ns| {
        address == ns
            || address
                .strip_prefix(ns.as_str())
                .is_some_and(|rest| rest.starts_with('/'))
    })
}

/// Whether every address `pattern` can match is inside one of
/// `namespaces`. Errs on the side of no, as [`Pattern::covers`] does.
pub fn covers(namespaces: &[String], pattern: &str) -> bool {
    namespaces.iter().any(|ns| {
        pattern == ns || Pattern::compile(&format!("{ns}/**")).is_ok_and(|p| p.covers(pattern))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ns(list: &[&str]) -> Vec<String> {
        parse(&list.iter().map(|s| s.to_string()).collect::<Vec<_>>()).unwrap()
    }

    #[test]
    fn a_namespace_is_kept_without_its_wildcard_or_slash() {
        assert_eq!(normalize("/myapp/**").unwrap(), "/myapp");
        assert_eq!(normalize(" /myapp/ ").unwrap(), "/myapp");
        assert_eq!(normalize("/a/b").unwrap(), "/a/b");
        for bad in [
            "", "/", "myapp", "/a/*/b", "/a/**/b", "/a//b", "/a{b,c}", "/**",
        ] {
            assert!(normalize(bad).is_err(), "{bad:?}");
        }
        assert_eq!(ns(&["/a", "/a/**", "", "/b"]), ["/a", "/b"]);
        assert_eq!(ns(&["/a/b", "/a", "/ab"]), ["/a", "/ab"]);
    }

    #[test]
    fn an_address_is_inside_its_namespace_and_nothing_like_it() {
        let mine = ns(&["/myapp", "/shared/lights"]);
        assert!(holds(&mine, "/myapp"));
        assert!(holds(&mine, "/myapp/x/y"));
        assert!(holds(&mine, "/shared/lights/1"));
        assert!(
            !holds(&mine, "/myapp2/x"),
            "a prefix of a segment is not inside"
        );
        assert!(!holds(&mine, "/shared/sound"));
        assert!(!holds(&mine, "/"));
        assert!(!holds(&[], "/myapp"));
    }

    #[test]
    fn a_pattern_is_inside_only_when_all_it_matches_is() {
        let mine = ns(&["/myapp"]);
        assert!(covers(&mine, "/myapp"));
        assert!(covers(&mine, "/myapp/**"));
        assert!(covers(&mine, "/myapp/*/level"));
        assert!(!covers(&mine, "/**"));
        assert!(!covers(&mine, "/*/level"));
        assert!(!covers(&mine, "/myapp*"));
        assert!(!covers(&mine, "/myapp2/**"));
        assert!(!covers(&mine, "/myapp/{a,../b}"));
    }
}
