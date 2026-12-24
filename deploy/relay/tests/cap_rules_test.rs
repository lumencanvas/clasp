//! App-config write rules applied to sessions that logged in with a
//! capability token.

#![cfg(feature = "caps")]

use clasp_caps::{CapabilityToken, CapabilityValidator};
use clasp_core::security::{TokenValidator, ValidationResult};
use clasp_core::Value;
use clasp_relay::app_config::{AppConfig, RuleWriteValidator};
use clasp_router::{RouterState, Session, WriteValidator};
use ed25519_dalek::SigningKey;
use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

fn anchor() -> SigningKey {
    SigningKey::from_bytes(&[7u8; 32])
}

fn rules() -> RuleWriteValidator {
    let config: AppConfig =
        serde_json::from_str(include_str!("../config/chat.json")).expect("chat.json parses");
    RuleWriteValidator::new(config.write_rules)
}

/// Log in the way the router does: validate the token, then copy its
/// subject and scopes onto the session.
fn session_for(token: &CapabilityToken) -> Session {
    let validator = CapabilityValidator::new(vec![anchor().verifying_key().to_bytes().to_vec()], 5);
    let encoded = token.encode().unwrap();
    let info = match validator.validate(&encoded) {
        ValidationResult::Valid(info) => info,
        other => panic!("token should validate, got {:?}", other),
    };
    let mut session = Session::stub(None);
    session.set_authenticated(encoded, info.subject, info.scopes);
    session
}

fn expiry() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 3600
}

/// Room meta owned by `creator`.
fn room_owned_by(state: &RouterState, room: &str, creator: &str) {
    let mut meta = HashMap::new();
    meta.insert("creatorId".to_string(), Value::String(creator.to_string()));
    let _ = state.set(
        &format!("/chat/room/{}/meta", room),
        Value::Map(meta),
        &"test".to_string(),
        None,
        false,
        false,
        None,
    );
}

/// A token without a subject holds write on the room tree. The rule says only
/// the room creator may change a room's admin list; the token's holder is not
/// the creator, so the write must be refused.
#[test]
fn a_capability_token_without_a_subject_does_not_skip_the_write_rules() {
    let token = CapabilityToken::create_root(
        &anchor(),
        vec!["write:/chat/room/**".to_string()],
        expiry(),
        None,
    )
    .unwrap();
    let session = session_for(&token);
    let state = RouterState::new();
    room_owned_by(&state, "r1", "alice");

    let result = rules().validate_write(
        "/chat/room/r1/admin/mallory",
        &Value::Bool(true),
        &session,
        &state,
    );
    assert!(
        result.is_err(),
        "a session with no identity changed an admin list guarded by a creator rule"
    );
}

fn token_for(subject: &str) -> CapabilityToken {
    CapabilityToken::create_root_with_subject(
        &anchor(),
        vec!["write:/chat/room/**".to_string()],
        expiry(),
        None,
        Some(subject.to_string()),
    )
    .unwrap()
}

/// The subject in a capability token is the session's identity for the rules.
#[test]
fn a_capability_token_subject_is_held_to_the_write_rules() {
    let state = RouterState::new();
    room_owned_by(&state, "r1", "alice");
    let v = rules();

    let alice = session_for(&token_for("alice"));
    assert_eq!(alice.subject.as_deref(), Some("alice"));
    assert!(v
        .validate_write("/chat/room/r1/admin/bob", &Value::Bool(true), &alice, &state)
        .is_ok());

    let mallory = session_for(&token_for("mallory"));
    assert!(v
        .validate_write("/chat/room/r1/admin/mallory", &Value::Bool(true), &mallory, &state)
        .is_err());
}

/// Without a subject, only paths that no rule covers stay writable.
#[test]
fn a_session_without_a_subject_keeps_paths_no_rule_covers() {
    let token = CapabilityToken::create_root(
        &anchor(),
        vec!["write:/chat/room/**".to_string()],
        expiry(),
        None,
    )
    .unwrap();
    let session = session_for(&token);
    let hi = Value::String("hi".to_string());
    assert!(rules()
        .validate_write("/chat/lobby/notice", &hi, &session, &RouterState::new())
        .is_ok());
    // Every path under a room is covered (the ban check), and a writer
    // with no identity could never be banned.
    assert!(rules()
        .validate_write("/chat/room/r1/messages", &hi, &session, &RouterState::new())
        .is_err());
}
