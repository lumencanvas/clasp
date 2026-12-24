//! The `federation` scope action: it names where a token may act as a
//! federation peer and grants nothing else.

use clasp_core::security::{parse_scopes, Action, Scope};
use clasp_core::types::SignalType;

#[test]
fn parses_and_prints() {
    let scope = Scope::parse("federation:/site/**").unwrap();
    assert_eq!(scope.action(), Action::Federation);
    assert_eq!(Action::Federation.to_string(), "federation");
    assert_eq!(scope.to_string(), "federation:/site/**");
    assert!(Scope::parse("federation[param]:/site/**").is_err());
}

#[test]
fn grants_no_read_or_write() {
    let scope = Scope::parse("federation:/**").unwrap();
    assert!(scope.allows(Action::Federation, "/site/x"));
    assert!(!scope.allows(Action::Read, "/site/x"));
    assert!(!scope.allows(Action::Write, "/site/x"));
    assert!(!scope.allows(Action::Admin, "/site/x"));
    assert!(!scope.allows_write("/site/x", SignalType::Param));
}

#[test]
fn only_federation_and_admin_grant_it() {
    let scopes = parse_scopes("read:/**,write:/**").unwrap();
    assert!(!scopes
        .iter()
        .any(|s| s.allows_pattern(Action::Federation, "/site/**")));

    let admin = Scope::parse("admin:/**").unwrap();
    assert!(admin.allows_pattern(Action::Federation, "/site/**"));

    let site = Scope::parse("federation:/site/**").unwrap();
    assert!(site.allows_pattern(Action::Federation, "/site/**"));
    assert!(site.allows_pattern(Action::Federation, "/site/a/*"));
    assert!(!site.allows_pattern(Action::Federation, "/**"));
    assert!(!site.allows_pattern(Action::Federation, "/other/**"));
}
