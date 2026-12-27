use super::*;
use serde_json::json;

fn settings(options: serde_json::Value) -> Result<Settings, String> {
    Settings::from_options("10.0.0.5", &options)
}

#[test]
fn the_defaults_are_an_open_anonymous_endpoint() {
    let s = settings(json!({ "points": [], "writes": true })).unwrap();
    assert_eq!(s.url, "opc.tcp://10.0.0.5:4840");
    assert_eq!(s.policy, SecurityPolicy::None);
    assert_eq!(s.mode, MessageSecurityMode::None);
    assert_eq!(s.user, None);
    assert_eq!(s.trust, Trust::First);
    assert_eq!(s.timeout, Duration::from_secs(5));
    assert!(!s.needs_identity());
}

#[test]
fn a_policy_signs_and_encrypts_unless_told() {
    let s = settings(json!({ "security_policy": "basic256sha256" })).unwrap();
    assert_eq!(s.policy, SecurityPolicy::Basic256Sha256);
    assert_eq!(s.mode, MessageSecurityMode::SignAndEncrypt);
    assert!(s.needs_identity());
    let s = settings(json!({
        "security_policy": "Aes256-Sha256-RsaPss",
        "security_mode": "sign",
    }))
    .unwrap();
    assert_eq!(s.mode, MessageSecurityMode::Sign);
    assert_eq!(s.policy, SecurityPolicy::Aes256Sha256RsaPss);
}

#[test]
fn mismatched_security_is_refused() {
    let no_mode = settings(json!({ "security_policy": "Basic256Sha256", "security_mode": "None" }));
    assert!(no_mode.unwrap_err().contains("needs security_mode"));
    let no_policy = settings(json!({ "security_mode": "Sign" }));
    assert!(no_policy.unwrap_err().contains("needs a security_policy"));
    let old = settings(json!({ "security_policy": "Basic128Rsa15" }));
    assert!(old
        .unwrap_err()
        .contains("is one of None, Basic256Sha256, Aes128Sha256RsaOaep, Aes256Sha256RsaPss"));
}

#[test]
fn a_user_signs_in_and_is_not_printed() {
    let s = settings(json!({ "username": "op", "password": "hunter2" })).unwrap();
    assert_eq!(s.user, Some(("op".into(), "hunter2".into())));
    assert!(s.needs_identity());
    assert!(!format!("{s:?}").contains("hunter2"));
    assert!(settings(json!({ "password": "x" })).is_err());
}

#[test]
fn trust_and_timeout_are_checked() {
    let s =
        settings(json!({ "trust": "listed", "timeout_ms": 250, "pki_dir": "/var/lib/clasp/pki" }))
            .unwrap();
    assert_eq!(s.trust, Trust::Listed);
    assert_eq!(s.timeout, Duration::from_millis(250));
    assert_eq!(s.pki_dir, PathBuf::from("/var/lib/clasp/pki"));
    assert!(settings(json!({ "trust": "maybe" })).is_err());
    assert!(settings(json!({ "timeout_ms": 5 })).is_err());
}
