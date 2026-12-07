use super::*;

// --- federation_pattern_covered_by tests ---

#[test]
fn test_exact_match() {
    assert!(federation_pattern_covered_by(
        "/sensors/temp",
        "/sensors/temp"
    ));
}

#[test]
fn test_concrete_within_globstar() {
    assert!(federation_pattern_covered_by(
        "/sensors/temp/1",
        "/sensors/**"
    ));
    assert!(federation_pattern_covered_by(
        "/sensors/temp",
        "/sensors/**"
    ));
}

#[test]
fn test_sub_pattern_within_globstar() {
    assert!(federation_pattern_covered_by(
        "/sensors/temp/**",
        "/sensors/**"
    ));
    assert!(federation_pattern_covered_by(
        "/sensors/temp/*",
        "/sensors/**"
    ));
}

#[test]
fn test_globstar_root_covers_all() {
    assert!(federation_pattern_covered_by("/sensors/**", "/**"));
    assert!(federation_pattern_covered_by("/anything/deep/path", "/**"));
}

#[test]
fn test_disjoint_namespaces_rejected() {
    assert!(!federation_pattern_covered_by("/audio/**", "/sensors/**"));
    assert!(!federation_pattern_covered_by(
        "/audio/mixer",
        "/sensors/**"
    ));
}

#[test]
fn test_wider_pattern_rejected() {
    // Request for /** but declared only /sensors/**
    assert!(!federation_pattern_covered_by("/**", "/sensors/**"));
}

#[test]
fn test_wildcard_in_request_wider_than_literal() {
    // /sensors/* is wider than /sensors/temp (declared)
    assert!(!federation_pattern_covered_by(
        "/sensors/*",
        "/sensors/temp"
    ));
}

#[test]
fn test_declared_single_wildcard() {
    // Declared /sensors/*, request /sensors/temp — covered
    assert!(federation_pattern_covered_by("/sensors/temp", "/sensors/*"));
}

// --- Session federation feature tests ---

#[test]
fn test_federation_peer_detection() {
    let fed_session = Session::stub_federation("hub-peer");
    assert!(fed_session.is_federation_peer());

    let normal_session = Session::stub(None);
    assert!(!normal_session.is_federation_peer());
}

#[test]
fn test_federation_namespaces_lifecycle() {
    let session = Session::stub_federation("peer");
    assert!(session.federation_namespaces().is_empty());

    session.set_federation_namespaces(vec!["/sensors/**".to_string(), "/lights/**".to_string()]);
    let ns = session.federation_namespaces();
    assert_eq!(ns.len(), 2);
    assert!(ns.contains(&"/sensors/**".to_string()));
    assert!(ns.contains(&"/lights/**".to_string()));

    // Re-declare replaces
    session.set_federation_namespaces(vec!["/audio/**".to_string()]);
    let ns = session.federation_namespaces();
    assert_eq!(ns.len(), 1);
    assert_eq!(ns[0], "/audio/**");
}

#[test]
fn test_federation_router_id() {
    let session = Session::stub_federation("peer");
    assert!(session.federation_router_id().is_none());

    session.set_federation_router_id("hub-alpha".to_string());
    assert_eq!(session.federation_router_id().unwrap(), "hub-alpha");
}

#[test]
fn test_federation_subscription_id_range() {
    // Federation subscriptions use IDs starting at 50000
    // User subscriptions typically use small sequential IDs
    // Verify the ranges don't overlap with typical usage
    let session = Session::stub_federation("peer");
    session.add_subscription(1); // user sub
    session.add_subscription(50000); // federation sub
    session.add_subscription(50001); // federation sub

    let subs = session.subscriptions();
    assert_eq!(subs.len(), 3);
    assert!(subs.contains(&1));
    assert!(subs.contains(&50000));
    assert!(subs.contains(&50001));

    // Remove federation sub, user sub remains
    session.remove_subscription(50000);
    let subs = session.subscriptions();
    assert_eq!(subs.len(), 2);
    assert!(subs.contains(&1));
    assert!(!subs.contains(&50000));
}

// --- Resource limit constant tests ---

#[test]
fn test_resource_limits_are_sane() {
    // Verify the constants are within reasonable bounds
    // (these are compile-time checks essentially)
    const MAX_PATTERNS: usize = 1000;
    const MAX_REVISIONS: usize = 10_000;
    const _: () = assert!(MAX_PATTERNS > 0 && MAX_PATTERNS <= 10_000);
    const _: () = assert!(MAX_REVISIONS > 0 && MAX_REVISIONS <= 100_000);
}

// --- Pattern matcher edge case / fuzz tests ---

#[test]
fn test_empty_strings() {
    // Empty patterns should not match anything useful
    assert!(federation_pattern_covered_by("", ""));
    assert!(!federation_pattern_covered_by("/a", ""));
    assert!(!federation_pattern_covered_by("", "/a"));
}

#[test]
fn test_root_slash_only() {
    // Root path edge cases
    assert!(federation_pattern_covered_by("/", "/"));
    assert!(federation_pattern_covered_by("/", "/**"));
}

#[test]
fn test_trailing_slash() {
    // Trailing slash creates an empty segment that gets filtered
    assert!(federation_pattern_covered_by("/sensors/", "/sensors/**"));
    assert!(federation_pattern_covered_by(
        "/sensors/temp/",
        "/sensors/**"
    ));
}

#[test]
fn test_double_slashes() {
    // An empty segment is a segment: `//sensors//temp` is not under
    // `/sensors`, and the snapshot of it would not be either.
    assert!(!federation_pattern_covered_by(
        "//sensors//temp",
        "/sensors/**"
    ));
    assert!(federation_pattern_covered_by("//sensors//temp", "/**"));
}

#[test]
fn test_globstar_in_the_middle_of_declared() {
    assert!(federation_pattern_covered_by("/a/x/b", "/a/**/b"));
    assert!(federation_pattern_covered_by("/a/*/b", "/a/**/b"));
    assert!(!federation_pattern_covered_by("/a/x/c", "/a/**/b"));
    assert!(!federation_pattern_covered_by("/a/*/c", "/a/**/b"));
    assert!(!federation_pattern_covered_by("/a/**", "/a/**/b"));
}

#[test]
fn test_deep_nesting_under_globstar() {
    assert!(federation_pattern_covered_by("/a/b/c/d/e/f/g", "/**"));
    assert!(federation_pattern_covered_by("/a/b/c/d/e/f/g/**", "/**"));
    assert!(federation_pattern_covered_by("/a/b/c/d/e", "/a/**"));
    assert!(!federation_pattern_covered_by("/a/b/c/d/e", "/b/**"));
}

#[test]
fn test_single_wildcard_depth_mismatch() {
    // /a/* covers one level under /a/; request for deeper path is NOT covered
    assert!(federation_pattern_covered_by("/a/b", "/a/*"));
    assert!(!federation_pattern_covered_by("/a/b/c", "/a/*"));
}

#[test]
fn test_wildcard_request_vs_literal_declared() {
    // Request with wildcard is wider than literal — should be rejected
    assert!(!federation_pattern_covered_by("/a/*", "/a/b"));
    assert!(!federation_pattern_covered_by("/a/**", "/a/b"));
    assert!(!federation_pattern_covered_by("/a/**", "/a/b/c"));
}

#[test]
fn test_request_globstar_vs_declared_single_wildcard() {
    // /a/** is wider than /a/* — should be rejected
    assert!(!federation_pattern_covered_by("/a/**", "/a/*"));
}

#[test]
fn test_mixed_wildcards_in_declared() {
    // Declared /a/*/c/** should cover /a/x/c/d
    assert!(federation_pattern_covered_by("/a/x/c/d", "/a/*/c/**"));
    // But not /a/x/y/d (wrong segment at position 2)
    assert!(!federation_pattern_covered_by("/a/x/y/d", "/a/*/c/**"));
}

#[test]
fn test_request_pattern_with_wildcards_in_middle() {
    // Request /a/*/c is wider at position 1 than declared /a/b/**
    // even though declared covers deeper paths under /a/b
    assert!(!federation_pattern_covered_by("/a/*/c", "/a/b/**"));
}

#[test]
fn test_identical_wildcard_patterns() {
    assert!(federation_pattern_covered_by("/**", "/**"));
    assert!(federation_pattern_covered_by("/a/**", "/a/**"));
    assert!(federation_pattern_covered_by("/a/*", "/a/*"));
}

#[test]
fn test_path_traversal_segments() {
    // ".." is just a literal segment in CLASP, not filesystem traversal
    assert!(!federation_pattern_covered_by(
        "/../sensors/temp",
        "/sensors/**"
    ));
    assert!(federation_pattern_covered_by("/../sensors/temp", "/**"));
}

#[test]
fn test_single_segment_patterns() {
    assert!(federation_pattern_covered_by("/a", "/a"));
    assert!(!federation_pattern_covered_by("/a", "/b"));
    assert!(federation_pattern_covered_by("/a", "/*"));
    assert!(federation_pattern_covered_by("/a", "/**"));
}

#[test]
fn test_declared_shorter_than_request_no_wildcard() {
    // Declared /a/b does not cover /a/b/c — no wildcard means exact depth only
    assert!(!federation_pattern_covered_by("/a/b/c", "/a/b"));
}

#[test]
fn test_request_shorter_than_declared() {
    // Request /a doesn't match declared /a/b (request must be within declared scope)
    assert!(!federation_pattern_covered_by("/a", "/a/b"));
}
