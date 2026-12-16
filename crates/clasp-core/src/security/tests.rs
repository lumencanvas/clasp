use super::*;

#[test]
fn default_ttl_is_skipped_only_when_asked() {
    let validator = CpskValidator::with_default_ttl(Duration::from_secs(60));
    let scopes = || vec![Scope::new(Action::Read, "/**").unwrap()];
    validator.register("cpsk_a".into(), TokenInfo::new("cpsk_a".into(), scopes()));
    validator
        .register_without_default_ttl("cpsk_b".into(), TokenInfo::new("cpsk_b".into(), scopes()));
    let expiry = |token: &str| match validator.validate(token) {
        ValidationResult::Valid(info) => info.expires_at,
        other => panic!("{token} should be valid, got {other:?}"),
    };
    assert!(expiry("cpsk_a").is_some());
    assert_eq!(expiry("cpsk_b"), None);
}

#[test]
fn test_action_allows() {
    assert!(Action::Admin.allows(Action::Read));
    assert!(Action::Admin.allows(Action::Write));
    assert!(Action::Admin.allows(Action::Admin));

    assert!(Action::Write.allows(Action::Read));
    assert!(Action::Write.allows(Action::Write));
    assert!(!Action::Write.allows(Action::Admin));

    assert!(Action::Read.allows(Action::Read));
    assert!(!Action::Read.allows(Action::Write));
    assert!(!Action::Read.allows(Action::Admin));
}

#[test]
fn test_action_from_str() {
    assert_eq!(Action::from_str("read").unwrap(), Action::Read);
    assert_eq!(Action::from_str("write").unwrap(), Action::Write);
    assert_eq!(Action::from_str("admin").unwrap(), Action::Admin);
    assert_eq!(Action::from_str("r").unwrap(), Action::Read);
    assert_eq!(Action::from_str("w").unwrap(), Action::Write);
    assert_eq!(Action::from_str("a").unwrap(), Action::Admin);
    assert!(Action::from_str("invalid").is_err());
}

#[test]
fn test_scope_parse() {
    let scope = Scope::parse("read:/**").unwrap();
    assert_eq!(scope.action(), Action::Read);
    assert!(scope.allows(Action::Read, "/any/path"));
    assert!(!scope.allows(Action::Write, "/any/path"));

    let scope = Scope::parse("write:/lights/**").unwrap();
    assert!(scope.allows(Action::Write, "/lights/room/1"));
    assert!(scope.allows(Action::Read, "/lights/room/1"));
    assert!(!scope.allows(Action::Write, "/sensors/temp"));
    assert!(!scope.allows(Action::Read, "/sensors/temp"));

    let scope = Scope::parse("admin:/**").unwrap();
    assert!(scope.allows(Action::Admin, "/any/path"));
    assert!(scope.allows(Action::Write, "/any/path"));
    assert!(scope.allows(Action::Read, "/any/path"));
}

#[test]
fn a_write_scope_can_be_limited_to_signal_types() {
    let scope = Scope::parse("write[param]:/mixer/**").unwrap();
    assert_eq!(scope.action(), Action::Write);
    assert_eq!(
        scope.signal_types(),
        Some(SignalTypes::of(SignalType::Param))
    );
    assert!(scope.allows_write("/mixer/ch/1", SignalType::Param));
    assert!(!scope.allows_write("/mixer/ch/1", SignalType::Event));
    assert!(!scope.allows_write("/other", SignalType::Param));
    // Its reads are not limited
    assert!(scope.allows(Action::Read, "/mixer/ch/1"));

    let scope = Scope::parse("write[event|stream]:/input/**").unwrap();
    assert!(scope.allows_write("/input/a", SignalType::Event));
    assert!(scope.allows_write("/input/a", SignalType::Stream));
    assert!(!scope.allows_write("/input/a", SignalType::Param));
    assert!(!scope.allows_write("/input/a", SignalType::Gesture));
    assert!(!scope.allows_write("/input/a", SignalType::Timeline));
    assert_eq!(scope.as_str(), "write[event|stream]:/input/**");
}

#[test]
fn a_scope_without_types_writes_every_type() {
    for raw in ["write:/a/**", "admin:/a/**"] {
        let scope = Scope::parse(raw).unwrap();
        assert_eq!(scope.signal_types(), None);
        for (signal, _) in SIGNAL_TYPE_NAMES {
            assert!(scope.allows_write("/a/b", signal), "{raw} {signal:?}");
        }
    }
    assert!(!Scope::parse("read:/a/**")
        .unwrap()
        .allows_write("/a/b", SignalType::Param));
}

/// A caller that asks about a write without naming its type is refused
/// by a typed scope, rather than allowed every type.
#[test]
fn a_typed_scope_does_not_answer_an_untyped_write() {
    let scope = Scope::parse("write[param]:/a/**").unwrap();
    assert!(!scope.allows(Action::Write, "/a/b"));
    assert!(!scope.allows(Action::Admin, "/a/b"));
    assert!(Scope::parse("write:/a/**")
        .unwrap()
        .allows(Action::Write, "/a/b"));
}

#[test]
fn malformed_signal_type_lists_are_rejected() {
    for bad in [
        "write[]:/a",
        "write[param:/a",
        "write[parm]:/a",
        "write[param|]:/a",
        "read[param]:/a",
        "admin[event]:/a",
    ] {
        assert!(Scope::parse(bad).is_err(), "{bad} should not parse");
    }
    // Names are case-insensitive and may be padded
    let scope = Scope::parse("WRITE[ Param | EVENT ]:/a").unwrap();
    assert_eq!(
        scope.signal_types(),
        Some(SignalTypes::of(SignalType::Param).with(SignalType::Event))
    );
}

#[test]
fn signal_type_lists_survive_a_comma_separated_scope_list() {
    let scopes = parse_scopes("write[event|stream]:/a/**,read:/b/**").unwrap();
    assert_eq!(scopes.len(), 2);
    assert!(scopes[0].allows_write("/a/x", SignalType::Stream));
}

#[test]
fn new_write_builds_the_same_scope_as_parse() {
    let built = Scope::new_write(
        "/a/**",
        SignalTypes::of(SignalType::Stream).with(SignalType::Event),
    )
    .unwrap();
    assert_eq!(built.as_str(), "write[event|stream]:/a/**");
    assert!(Scope::new_write("/a/**", SignalTypes::NONE).is_err());
}

#[test]
fn signal_type_set_operations() {
    let ev = SignalTypes::of(SignalType::Event);
    let ev_st = ev.with(SignalType::Stream);
    assert!(ev.is_subset(ev_st));
    assert!(!ev_st.is_subset(ev));
    assert!(SignalTypes::NONE.is_subset(ev));
    assert_eq!(
        ev_st.iter().collect::<Vec<_>>(),
        vec![SignalType::Event, SignalType::Stream]
    );
    assert_eq!("stream|event".parse::<SignalTypes>().unwrap(), ev_st);
    assert_eq!(ev_st.to_string(), "event|stream");
}

#[test]
fn test_scope_wildcards() {
    let scope = Scope::parse("read:/lumen/scene/*/layer/**").unwrap();
    assert!(scope.allows(Action::Read, "/lumen/scene/0/layer/1/opacity"));
    assert!(scope.allows(Action::Read, "/lumen/scene/main/layer/2"));
    assert!(!scope.allows(Action::Read, "/lumen/scene/0/effect"));
}

#[test]
fn test_token_info() {
    let scopes = vec![
        Scope::parse("read:/**").unwrap(),
        Scope::parse("write:/lights/**").unwrap(),
    ];
    let info = TokenInfo::new("test_token".to_string(), scopes);

    assert!(info.has_scope(Action::Read, "/any/path"));
    assert!(info.has_scope(Action::Write, "/lights/room"));
    assert!(!info.has_scope(Action::Write, "/sensors/temp"));
    assert!(!info.is_expired());
}

/// A scope checked against a pattern must cover all of it: matching the
/// pattern as if it were an address lets `*` match a `**` segment.
#[test]
fn a_pattern_is_allowed_only_if_the_scope_covers_all_of_it() {
    let one_level = Scope::parse("read:/public/*").unwrap();
    assert!(
        one_level.allows(Action::Read, "/public/**"),
        "the address form"
    );
    assert!(!one_level.allows_pattern(Action::Read, "/public/**"));
    assert!(one_level.allows_pattern(Action::Read, "/public/*"));
    assert!(one_level.allows_pattern(Action::Read, "/public/a"));

    let typed = Scope::parse("write[event]:/a/**").unwrap();
    assert!(!typed.allows_pattern(Action::Write, "/a/**"));
    assert!(typed.allows_pattern(Action::Read, "/a/**"));

    let admin_one_level = TokenInfo::new("t".to_string(), vec![Scope::parse("admin:/*").unwrap()]);
    assert!(admin_one_level.has_scope(Action::Admin, "/**"));
    assert!(!admin_one_level.has_scope_for_pattern(Action::Admin, "/**"));
    let admin = TokenInfo::new("t".to_string(), vec![Scope::parse("admin:/**").unwrap()]);
    assert!(admin.has_scope_for_pattern(Action::Admin, "/**"));
}

#[test]
fn test_token_expiry() {
    let scopes = vec![Scope::parse("read:/**").unwrap()];
    let info = TokenInfo::new("test_token".to_string(), scopes)
        .with_expires_at(SystemTime::now() - Duration::from_secs(1));
    assert!(info.is_expired());

    let scopes = vec![Scope::parse("read:/**").unwrap()];
    let info =
        TokenInfo::new("test_token".to_string(), scopes).with_expires_in(Duration::from_secs(3600));
    assert!(!info.is_expired());
}

#[test]
fn test_cpsk_validator() {
    let validator = CpskValidator::new();

    // Generate and register a token
    let token = CpskValidator::generate_token();
    assert!(token.starts_with("cpsk_"));
    assert_eq!(token.len(), 37); // "cpsk_" + 32 chars

    let scopes = vec![Scope::parse("read:/**").unwrap()];
    let info = TokenInfo::new(token.clone(), scopes);
    validator.register(token.clone(), info);

    // Validate
    match validator.validate(&token) {
        ValidationResult::Valid(info) => {
            assert!(info.has_scope(Action::Read, "/test"));
        }
        _ => panic!("expected valid token"),
    }

    // Unknown token
    match validator.validate("cpsk_unknown") {
        ValidationResult::Invalid(_) => {}
        _ => panic!("expected invalid token"),
    }

    // Wrong prefix
    match validator.validate("jwt_token") {
        ValidationResult::NotMyToken => {}
        _ => panic!("expected not my token"),
    }

    // Revoke
    assert!(validator.revoke(&token));
    match validator.validate(&token) {
        ValidationResult::Invalid(_) => {}
        _ => panic!("expected invalid after revoke"),
    }
}

#[test]
fn test_validator_chain() {
    let mut chain = ValidatorChain::new();

    let cpsk = CpskValidator::new();
    let token = CpskValidator::generate_token();
    let scopes = vec![Scope::parse("admin:/**").unwrap()];
    cpsk.register(token.clone(), TokenInfo::new(token.clone(), scopes));
    chain.add(cpsk);

    match chain.validate(&token) {
        ValidationResult::Valid(_) => {}
        _ => panic!("expected valid token"),
    }

    match chain.validate("unknown_token") {
        ValidationResult::Invalid(_) => {}
        _ => panic!("expected invalid token"),
    }
}

#[test]
fn test_validator_chain_as_trait_object() {
    let mut chain = ValidatorChain::new();

    let cpsk = CpskValidator::new();
    let token = CpskValidator::generate_token();
    let scopes = vec![Scope::parse("admin:/**").unwrap()];
    cpsk.register(token.clone(), TokenInfo::new(token.clone(), scopes));
    chain.add(cpsk);

    // Use through &dyn TokenValidator (trait object dispatch)
    let validator: &dyn TokenValidator = &chain;
    assert_eq!(validator.name(), "ValidatorChain");

    match validator.validate(&token) {
        ValidationResult::Valid(info) => {
            assert!(info.has_scope(Action::Admin, "/any/path"));
        }
        _ => panic!("expected valid token through trait object"),
    }

    match validator.validate("unknown_prefix_token") {
        ValidationResult::Invalid(_) => {}
        _ => panic!("expected invalid for unknown token"),
    }
}

#[test]
fn test_parse_scopes() {
    let scopes = parse_scopes("read:/**, write:/lights/**").unwrap();
    assert_eq!(scopes.len(), 2);
    assert!(scopes[0].allows(Action::Read, "/any"));
    assert!(scopes[1].allows(Action::Write, "/lights/1"));
}

#[test]
fn test_parse_duration() {
    assert_eq!(
        parse_duration("7d").unwrap(),
        Duration::from_secs(7 * 86400)
    );
    assert_eq!(
        parse_duration("24h").unwrap(),
        Duration::from_secs(24 * 3600)
    );
    assert_eq!(parse_duration("30m").unwrap(), Duration::from_secs(30 * 60));
    assert_eq!(parse_duration("60s").unwrap(), Duration::from_secs(60));
    assert_eq!(parse_duration("120").unwrap(), Duration::from_secs(120));
    assert!(parse_duration("").is_err());
    assert!(parse_duration("abc").is_err());
}

#[test]
fn test_security_mode() {
    assert_eq!(SecurityMode::from_str("open").unwrap(), SecurityMode::Open);
    assert_eq!(
        SecurityMode::from_str("authenticated").unwrap(),
        SecurityMode::Authenticated
    );
    assert_eq!(
        SecurityMode::from_str("auth").unwrap(),
        SecurityMode::Authenticated
    );
}

#[test]
fn test_cpsk_default_ttl() {
    let validator = CpskValidator::with_default_ttl(Duration::from_secs(3600));
    let token = CpskValidator::generate_token();
    let scopes = vec![Scope::parse("read:/**").unwrap()];

    // Register without explicit expiry — default TTL should be applied
    let info = TokenInfo::new(token.clone(), scopes);
    assert!(info.expires_at.is_none());
    validator.register(token.clone(), info);

    // Token should have an expiry now
    let tokens = validator.tokens.read().unwrap();
    let stored = tokens.get(&token).unwrap();
    assert!(stored.expires_at.is_some());
    assert!(!stored.is_expired());
}

#[test]
fn test_cpsk_default_ttl_no_override() {
    let validator = CpskValidator::with_default_ttl(Duration::from_secs(3600));
    let token = CpskValidator::generate_token();
    let scopes = vec![Scope::parse("read:/**").unwrap()];

    // Register with explicit expiry — default TTL should NOT override
    let explicit_expiry = SystemTime::now() + Duration::from_secs(7200);
    let info = TokenInfo::new(token.clone(), scopes).with_expires_at(explicit_expiry);
    validator.register(token.clone(), info);

    let tokens = validator.tokens.read().unwrap();
    let stored = tokens.get(&token).unwrap();
    // Should keep the explicit 7200s expiry, not the 3600s default
    let stored_expiry = stored.expires_at.unwrap();
    let diff = stored_expiry
        .duration_since(SystemTime::now())
        .unwrap()
        .as_secs();
    assert!(diff > 3600, "explicit expiry should be preserved");
}

#[test]
fn test_cpsk_token_uniqueness() {
    use std::collections::HashSet;

    let mut tokens = HashSet::new();
    for _ in 0..10_000 {
        let token = CpskValidator::generate_token();
        assert!(
            tokens.insert(token.clone()),
            "duplicate token generated: {}",
            token
        );
    }
    assert_eq!(tokens.len(), 10_000);
}

#[test]
fn test_cpsk_token_format() {
    let token = CpskValidator::generate_token();
    assert!(token.starts_with("cpsk_"));
    // UUID simple format is 32 hex chars, so total is 37 chars
    assert_eq!(token.len(), 37);
    // Verify the UUID part is valid hex
    let uuid_part = &token[5..];
    assert!(uuid_part.chars().all(|c| c.is_ascii_hexdigit()));
}
