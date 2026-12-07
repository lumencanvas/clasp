use super::*;

#[test]
fn test_subscription_matching() {
    let sub = Subscription::new(
        1,
        "session1".to_string(),
        "/lumen/scene/*/layer/*/opacity",
        vec![],
        SubscribeOptions::default(),
    )
    .unwrap();

    assert!(sub.matches("/lumen/scene/0/layer/3/opacity", None));
    assert!(!sub.matches("/lumen/scene/0/opacity", None));
}

#[test]
fn test_manager() {
    let manager = SubscriptionManager::new();

    let sub = Subscription::new(
        1,
        "session1".to_string(),
        "/test/**",
        vec![],
        SubscribeOptions::default(),
    )
    .unwrap();

    manager.add(sub);

    let subscribers = manager.find_subscribers("/test/foo/bar", None);
    assert!(subscribers.contains(&"session1".to_string()));
}

#[test]
fn add_displaces_prior_subscription_reusing_the_same_id() {
    let manager = SubscriptionManager::new();
    let sub_a = Subscription::new(
        1,
        "s1".to_string(),
        "/room/a/**",
        vec![],
        SubscribeOptions::default(),
    )
    .unwrap();
    let sub_b = Subscription::new(
        1,
        "s1".to_string(),
        "/room/b/**",
        vec![],
        SubscribeOptions::default(),
    )
    .unwrap();

    assert!(manager.add(sub_a).is_none(), "first add displaces nothing");

    // Re-using id 1 with a new pattern returns the displaced subscription
    // (so the caller can release its old cross-pod interest)...
    let displaced = manager
        .add(sub_b)
        .expect("re-using the id should displace the prior subscription");
    assert_eq!(displaced.pattern.address().as_str(), "/room/a/**");

    // ...and the old pattern must no longer match for this session, while the
    // new one does. Without the displacement cleanup the old trie entry would
    // leak and keep matching.
    assert!(
        !manager
            .find_subscribers("/room/a/1", None)
            .contains(&"s1".to_string()),
        "the displaced pattern must stop matching"
    );
    assert!(
        manager
            .find_subscribers("/room/b/1", None)
            .contains(&"s1".to_string()),
        "the new pattern matches"
    );
}

#[test]
fn test_root_globstar_subscription() {
    // Test that "/**" subscriptions match all addresses
    let manager = SubscriptionManager::new();

    let sub = Subscription::new(
        1,
        "session1".to_string(),
        "/**",
        vec![],
        SubscribeOptions::default(),
    )
    .unwrap();

    manager.add(sub);

    // Should match any address
    let subscribers = manager.find_subscribers("/a/b/c", None);
    assert!(
        subscribers.contains(&"session1".to_string()),
        "/** should match /a/b/c"
    );

    let subscribers = manager.find_subscribers("/foo", None);
    assert!(
        subscribers.contains(&"session1".to_string()),
        "/** should match /foo"
    );

    let subscribers = manager.find_subscribers("/deeply/nested/path/here", None);
    assert!(
        subscribers.contains(&"session1".to_string()),
        "/** should match deeply nested paths"
    );
}

#[test]
fn test_prefix_globstar_matches_single_trailing_segment() {
    // Regression for the 2026-01-25 stress report, which found that a
    // `/prefix/**` pattern failed to match `/prefix/<single-segment>`.
    // A multi-segment prefix followed by `**` must match any depth of
    // trailing path, one segment included. Not the prefix itself: a
    // trailing `**` needs a segment, as in `glob_match`, which the
    // snapshot, the scopes and the clients use.
    let manager = SubscriptionManager::new();
    manager.add(
        Subscription::new(
            1,
            "s".to_string(),
            "/stress-test/run/patterns/**",
            vec![],
            SubscribeOptions::default(),
        )
        .unwrap(),
    );

    for addr in [
        "/stress-test/run/patterns/a",
        "/stress-test/run/patterns/a/b/c",
    ] {
        assert!(
            manager
                .find_subscribers(addr, None)
                .contains(&"s".to_string()),
            "/stress-test/run/patterns/** should match {addr}"
        );
    }

    assert!(manager
        .find_subscribers("/stress-test/run/patterns", None)
        .is_empty());
    assert!(
        !manager
            .find_subscribers("/stress-test/other", None)
            .contains(&"s".to_string()),
        "/stress-test/run/patterns/** should not match a different prefix"
    );
}

#[test]
fn test_multiple_globstar_patterns() {
    // Test multiple globstar patterns coexisting
    let manager = SubscriptionManager::new();

    // Root globstar
    manager.add(
        Subscription::new(
            1,
            "global".to_string(),
            "/**",
            vec![],
            SubscribeOptions::default(),
        )
        .unwrap(),
    );

    // Specific prefix globstar
    manager.add(
        Subscription::new(
            2,
            "lumen".to_string(),
            "/lumen/**",
            vec![],
            SubscribeOptions::default(),
        )
        .unwrap(),
    );

    // Non-matching prefix globstar
    manager.add(
        Subscription::new(
            3,
            "other".to_string(),
            "/other/**",
            vec![],
            SubscribeOptions::default(),
        )
        .unwrap(),
    );

    // /lumen/scene/0 should match both "global" (/**) and "lumen" (/lumen/**)
    let subscribers = manager.find_subscribers("/lumen/scene/0", None);
    assert!(subscribers.contains(&"global".to_string()));
    assert!(subscribers.contains(&"lumen".to_string()));
    assert!(!subscribers.contains(&"other".to_string()));

    // /other/data should match "global" and "other"
    let subscribers = manager.find_subscribers("/other/data", None);
    assert!(subscribers.contains(&"global".to_string()));
    assert!(subscribers.contains(&"other".to_string()));
    assert!(!subscribers.contains(&"lumen".to_string()));
}

#[test]
fn test_remove_cleans_up_by_prefix() {
    let manager = SubscriptionManager::new();

    // Add a subscription
    let sub = Subscription::new(
        1,
        "session1".to_string(),
        "/test/**",
        vec![],
        SubscribeOptions::default(),
    )
    .unwrap();

    manager.add(sub);
    assert_eq!(manager.len(), 1);

    // Remove the subscription
    let removed = manager.remove(&"session1".to_string(), 1);
    assert!(removed.is_some());
    assert_eq!(manager.len(), 0);

    // by_prefix should be cleaned up (empty entries removed)
    // We can verify this indirectly by checking that a new subscription
    // to the same prefix works correctly
    let sub2 = Subscription::new(
        2,
        "session2".to_string(),
        "/test/**",
        vec![],
        SubscribeOptions::default(),
    )
    .unwrap();

    manager.add(sub2);
    let subscribers = manager.find_subscribers("/test/foo", None);
    assert_eq!(subscribers.len(), 1);
    assert!(subscribers.contains(&"session2".to_string()));
}

#[test]
fn test_remove_session_cleans_up_by_prefix() {
    let manager = SubscriptionManager::new();

    // Add multiple subscriptions for one session
    manager.add(
        Subscription::new(
            1,
            "session1".to_string(),
            "/test/**",
            vec![],
            SubscribeOptions::default(),
        )
        .unwrap(),
    );
    manager.add(
        Subscription::new(
            2,
            "session1".to_string(),
            "/other/**",
            vec![],
            SubscribeOptions::default(),
        )
        .unwrap(),
    );

    // Add subscription for different session
    manager.add(
        Subscription::new(
            1,
            "session2".to_string(),
            "/test/**",
            vec![],
            SubscribeOptions::default(),
        )
        .unwrap(),
    );

    assert_eq!(manager.len(), 3);

    // Remove all subscriptions for session1
    manager.remove_session(&"session1".to_string());
    assert_eq!(manager.len(), 1);

    // Session2 should still get messages
    let subscribers = manager.find_subscribers("/test/foo", None);
    assert_eq!(subscribers.len(), 1);
    assert!(subscribers.contains(&"session2".to_string()));

    // /other/** should have no subscribers
    let subscribers = manager.find_subscribers("/other/foo", None);
    assert_eq!(subscribers.len(), 0);
}

// --- Additional trie-specific tests ---

#[test]
fn test_exact_address_match() {
    let manager = SubscriptionManager::new();
    manager.add(
        Subscription::new(
            1,
            "s1".to_string(),
            "/chat/room/abc/messages",
            vec![],
            SubscribeOptions::default(),
        )
        .unwrap(),
    );

    assert_eq!(
        manager
            .find_subscribers("/chat/room/abc/messages", None)
            .len(),
        1
    );
    assert_eq!(
        manager
            .find_subscribers("/chat/room/xyz/messages", None)
            .len(),
        0
    );
    assert_eq!(manager.find_subscribers("/chat/room/abc", None).len(), 0);
}

#[test]
fn test_single_wildcard() {
    let manager = SubscriptionManager::new();
    manager.add(
        Subscription::new(
            1,
            "s1".to_string(),
            "/chat/room/*/messages",
            vec![],
            SubscribeOptions::default(),
        )
        .unwrap(),
    );

    assert_eq!(
        manager
            .find_subscribers("/chat/room/abc/messages", None)
            .len(),
        1
    );
    assert_eq!(
        manager
            .find_subscribers("/chat/room/xyz/messages", None)
            .len(),
        1
    );
    // * should not match multiple segments
    assert_eq!(
        manager
            .find_subscribers("/chat/room/a/b/messages", None)
            .len(),
        0
    );
}

/// Segment matching as documented: `*` is one segment, `**` zero or
/// more segments in the middle of a pattern and one or more at its end.
fn reference_matches(pattern: &[&str], address: &[&str]) -> bool {
    match pattern.split_first() {
        None => address.is_empty(),
        Some((&"**", [])) => !address.is_empty(),
        Some((&"**", rest)) => (0..=address.len()).any(|k| reference_matches(rest, &address[k..])),
        Some((&"*", rest)) => !address.is_empty() && reference_matches(rest, &address[1..]),
        Some((literal, rest)) => {
            address.first() == Some(literal) && reference_matches(rest, &address[1..])
        }
    }
}

/// Live delivery matches the reference on every pattern of up to four
/// segments built from literals, `*` and `**`, for every address of up
/// to four segments. `glob_match` (the snapshot, the scopes, the Rust
/// client) never matches more than the reference; it matches less in a
/// few patterns where a `**` must take a segment equal to the literal
/// after it (`/**/a/*` misses `/a/a/a`), a bug of glob-match 0.2.
#[test]
fn delivery_matches_the_reference() {
    fn sequences(alphabet: &[&str], max: usize) -> Vec<Vec<String>> {
        let mut all = Vec::new();
        let mut level: Vec<Vec<String>> = vec![Vec::new()];
        for _ in 0..max {
            let mut next = Vec::new();
            for prefix in &level {
                for seg in alphabet {
                    let mut longer = prefix.clone();
                    longer.push(seg.to_string());
                    next.push(longer);
                }
            }
            all.extend(next.iter().cloned());
            level = next;
        }
        all
    }
    let path = |segs: &[String]| format!("/{}", segs.join("/"));
    let addresses = sequences(&["a", "b", "c"], 4);
    let mut wrong = Vec::new();
    for pattern in sequences(&["a", "b", "*", "**"], 4) {
        let pattern_str = path(&pattern);
        let pattern_segs: Vec<&str> = pattern.iter().map(String::as_str).collect();
        let manager = SubscriptionManager::new();
        manager.add(
            Subscription::new(1, "s".to_string(), &pattern_str, vec![], Default::default())
                .unwrap(),
        );
        for address in &addresses {
            let address_str = path(address);
            let address_segs: Vec<&str> = address.iter().map(String::as_str).collect();
            let expected = reference_matches(&pattern_segs, &address_segs);
            let delivered = !manager.find_subscribers(&address_str, None).is_empty();
            if delivered != expected {
                wrong.push(format!("delivery {pattern_str} {address_str}: {delivered}"));
            }
            if clasp_core::address::glob_match(&pattern_str, &address_str) && !expected {
                wrong.push(format!("glob_match {pattern_str} {address_str}: true"));
            }
        }
    }
    assert!(wrong.is_empty(), "{:#?}", &wrong[..wrong.len().min(20)]);
}

/// A trailing `**` matches one or more segments, a `**` in the middle
/// zero or more, as `glob_match` does. Live delivery once also gave
/// `/chat/**` subscribers `/chat` itself, which their snapshot, their
/// scope and the Rust and JS clients all left out.
#[test]
fn test_globstar_matches_zero_segments_only_in_the_middle() {
    let manager = SubscriptionManager::new();
    manager.add(
        Subscription::new(
            1,
            "s1".to_string(),
            "/chat/**",
            vec![],
            SubscribeOptions::default(),
        )
        .unwrap(),
    );

    manager.add(
        Subscription::new(
            2,
            "s2".to_string(),
            "/chat/**/text",
            vec![],
            SubscribeOptions::default(),
        )
        .unwrap(),
    );

    // A trailing ** does not match zero segments (just /chat)
    assert!(manager.find_subscribers("/chat", None).is_empty());
    // One in the middle does
    assert_eq!(manager.find_subscribers("/chat/text", None).len(), 2);
    // ** matches one segment
    assert_eq!(manager.find_subscribers("/chat/room", None).len(), 1);
    // ** matches many segments
    assert_eq!(
        manager
            .find_subscribers("/chat/room/abc/messages", None)
            .len(),
        1
    );
}

#[test]
fn test_signal_type_filtering() {
    let manager = SubscriptionManager::new();
    manager.add(
        Subscription::new(
            1,
            "s1".to_string(),
            "/data/**",
            vec![SignalType::Param],
            SubscribeOptions::default(),
        )
        .unwrap(),
    );
    manager.add(
        Subscription::new(
            1,
            "s2".to_string(),
            "/data/**",
            vec![SignalType::Event],
            SubscribeOptions::default(),
        )
        .unwrap(),
    );
    manager.add(
        Subscription::new(
            1,
            "s3".to_string(),
            "/data/**",
            vec![], // matches all types
            SubscribeOptions::default(),
        )
        .unwrap(),
    );

    let param_subs = manager.find_subscribers("/data/x", Some(SignalType::Param));
    assert!(param_subs.contains(&"s1".to_string()));
    assert!(!param_subs.contains(&"s2".to_string()));
    assert!(param_subs.contains(&"s3".to_string()));

    let event_subs = manager.find_subscribers("/data/x", Some(SignalType::Event));
    assert!(!event_subs.contains(&"s1".to_string()));
    assert!(event_subs.contains(&"s2".to_string()));
    assert!(event_subs.contains(&"s3".to_string()));

    // None signal_type matches all
    let all_subs = manager.find_subscribers("/data/x", None);
    assert_eq!(all_subs.len(), 3);
}

#[test]
fn test_multiple_wildcards_in_pattern() {
    let manager = SubscriptionManager::new();
    manager.add(
        Subscription::new(
            1,
            "s1".to_string(),
            "/scene/*/layer/*/opacity",
            vec![],
            SubscribeOptions::default(),
        )
        .unwrap(),
    );

    assert_eq!(
        manager
            .find_subscribers("/scene/0/layer/3/opacity", None)
            .len(),
        1
    );
    assert_eq!(
        manager
            .find_subscribers("/scene/main/layer/bg/opacity", None)
            .len(),
        1
    );
    assert_eq!(
        manager
            .find_subscribers("/scene/0/layer/3/color", None)
            .len(),
        0
    );
}

#[test]
fn test_overlapping_patterns() {
    let manager = SubscriptionManager::new();

    // Exact match
    manager.add(
        Subscription::new(
            1,
            "exact".to_string(),
            "/chat/room/abc/messages",
            vec![],
            SubscribeOptions::default(),
        )
        .unwrap(),
    );

    // Wildcard match
    manager.add(
        Subscription::new(
            1,
            "wild".to_string(),
            "/chat/room/*/messages",
            vec![],
            SubscribeOptions::default(),
        )
        .unwrap(),
    );

    // Globstar match
    manager.add(
        Subscription::new(
            1,
            "glob".to_string(),
            "/chat/**",
            vec![],
            SubscribeOptions::default(),
        )
        .unwrap(),
    );

    // Root globstar
    manager.add(
        Subscription::new(
            1,
            "root".to_string(),
            "/**",
            vec![],
            SubscribeOptions::default(),
        )
        .unwrap(),
    );

    let subs = manager.find_subscribers("/chat/room/abc/messages", None);
    assert_eq!(subs.len(), 4, "All four patterns should match");
    assert!(subs.contains(&"exact".to_string()));
    assert!(subs.contains(&"wild".to_string()));
    assert!(subs.contains(&"glob".to_string()));
    assert!(subs.contains(&"root".to_string()));
}

#[test]
fn test_trie_prunes_empty_nodes() {
    let manager = SubscriptionManager::new();

    manager.add(
        Subscription::new(
            1,
            "s1".to_string(),
            "/a/b/c",
            vec![],
            SubscribeOptions::default(),
        )
        .unwrap(),
    );
    manager.add(
        Subscription::new(
            2,
            "s1".to_string(),
            "/a/b/d",
            vec![],
            SubscribeOptions::default(),
        )
        .unwrap(),
    );

    manager.remove(&"s1".to_string(), 1);
    assert_eq!(manager.len(), 1);

    // /a/b/d should still work
    assert_eq!(manager.find_subscribers("/a/b/d", None).len(), 1);
    // /a/b/c should no longer match
    assert_eq!(manager.find_subscribers("/a/b/c", None).len(), 0);

    manager.remove(&"s1".to_string(), 2);
    assert_eq!(manager.len(), 0);
    assert!(manager.is_empty());
}

fn sub(id: u32, session: &str, pattern: &str) -> Subscription {
    Subscription::new(
        id,
        session.to_string(),
        pattern,
        vec![],
        SubscribeOptions::default(),
    )
    .unwrap()
}

/// An address is untrusted input (client PUBLISH/SET, cross-pod bus). One
/// that starts with a multibyte character used to be byte-sliced at offset
/// 1, which is not a char boundary, and panicked.
#[test]
fn find_subscribers_does_not_panic_on_multibyte_first_char() {
    let manager = SubscriptionManager::new();
    manager.add(sub(1, "all", "/**"));
    manager.add(sub(1, "x", "/x"));

    for address in [
        "\u{e9}/x",
        "\u{e9}",
        "\u{1F600}",
        "\u{1F600}/a/b",
        "\u{65e5}\u{672c}/\u{8a9e}",
    ] {
        // Must not panic; the catch-all still sees it.
        let subs = manager.find_subscribers(address, None);
        assert!(subs.contains(&"all".to_string()), "address {address:?}");
    }

    // The first character is part of the first segment, not discarded.
    assert!(!manager
        .find_subscribers("\u{e9}/x", None)
        .contains(&"x".to_string()));
}

/// Multibyte segments after a leading slash are ordinary literal segments.
/// This pins behaviour that already held before the leading-character
/// fix. The regression tests for that panic are
/// `find_subscribers_does_not_panic_on_multibyte_first_char` and
/// `find_subscribers_without_leading_slash_keeps_first_char`.
#[test]
fn find_subscribers_matches_multibyte_segments() {
    let manager = SubscriptionManager::new();
    manager.add(sub(1, "s1", "/\u{e9}/x"));
    manager.add(sub(2, "s2", "/\u{e9}/*"));

    let subs = manager.find_subscribers("/\u{e9}/x", None);
    assert!(subs.contains(&"s1".to_string()));
    assert!(subs.contains(&"s2".to_string()));
    assert!(manager.find_subscribers("/e/x", None).is_empty());
}

/// An address with no leading slash is segmented as if it had one. The
/// first character must not be dropped: "foo/bar" used to be looked up as
/// "oo/bar" and reach subscribers of an unrelated address.
#[test]
fn find_subscribers_without_leading_slash_keeps_first_char() {
    let manager = SubscriptionManager::new();
    manager.add(sub(1, "foo", "/foo/bar"));
    manager.add(sub(1, "oo", "/oo/bar"));
    manager.add(sub(1, "all", "/**"));

    let mut subs = manager.find_subscribers("foo/bar", None);
    subs.sort();
    assert_eq!(subs, vec!["all".to_string(), "foo".to_string()]);

    // A single character with no slash is one segment, not the root.
    manager.add(sub(2, "root", "/"));
    let subs = manager.find_subscribers("x", None);
    assert!(!subs.contains(&"root".to_string()));

    // Empty and "/" both address the root, as before.
    assert!(manager
        .find_subscribers("", None)
        .contains(&"root".to_string()));
    assert!(manager
        .find_subscribers("/", None)
        .contains(&"root".to_string()));
}
