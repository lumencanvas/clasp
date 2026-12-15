//! Any address a router accepts compiles as a pattern.

use clasp_core::address::Pattern;

/// Characters that mean something in a regular expression are ordinary in
/// a CLASP address. Pattern::compile built a regex it never used, and an
/// unbalanced `(` or `[` made it refuse the pattern.
#[test]
fn regex_characters_are_ordinary() {
    for pattern in ["/a/b(/*", "/a/(x/**", "/a/x)/*", "/lights/+1/*", "/a.b/**"] {
        let compiled = Pattern::compile(pattern)
            .unwrap_or_else(|e| panic!("{pattern} must compile: {e}"));
        assert!(compiled.matches(&pattern.replace("**", "q").replace('*', "q")));
    }
}
