//! Capability tokens with write scopes limited to signal types.

use clasp_caps::{CapabilityToken, CapabilityValidator};
use clasp_core::security::{TokenValidator, ValidationResult};
use clasp_core::SignalType;
use ed25519_dalek::{Signer, SigningKey};
use std::time::{SystemTime, UNIX_EPOCH};

fn expiry() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 3600
}

fn anchor() -> SigningKey {
    SigningKey::from_bytes(&[1u8; 32])
}

fn holder() -> SigningKey {
    SigningKey::from_bytes(&[2u8; 32])
}

fn public(key: &SigningKey) -> Vec<u8> {
    key.verifying_key().to_bytes().to_vec()
}

fn validate(token: &CapabilityToken) -> ValidationResult {
    CapabilityValidator::new(vec![public(&anchor())], 5).validate(&token.encode().unwrap())
}

fn grant(scope: &str) -> CapabilityToken {
    CapabilityToken::create_root(
        &anchor(),
        vec![scope.to_string()],
        expiry(),
        Some(public(&holder())),
    )
    .unwrap()
}

fn delegate(
    parent: &CapabilityToken,
    scope: &str,
) -> Result<CapabilityToken, clasp_caps::CapError> {
    parent.delegate(&holder(), vec![scope.to_string()], expiry(), None)
}

/// A typed scope in a token reaches the session with its types.
#[test]
fn a_typed_scope_is_granted_as_written() {
    let token = CapabilityToken::create_root(
        &anchor(),
        vec!["write[param]:/mix/**".to_string()],
        expiry(),
        None,
    )
    .unwrap();
    match validate(&token) {
        ValidationResult::Valid(info) => {
            assert_eq!(info.scopes.len(), 1, "the typed scope was dropped");
            assert!(info.scopes[0].allows_write("/mix/a", SignalType::Param));
            assert!(!info.scopes[0].allows_write("/mix/a", SignalType::Event));
        }
        other => panic!("expected Valid, got {:?}", other),
    }
}

/// Delegation can narrow the types, never widen them.
#[test]
fn delegation_narrows_signal_types() {
    let untyped = grant("write:/x/**");
    assert!(delegate(&untyped, "write[event]:/x/**").is_ok());
    assert!(delegate(&untyped, "write[event|stream]:/x/a/**").is_ok());

    let events = grant("write[event|stream]:/x/**");
    assert!(delegate(&events, "write[stream]:/x/**").is_ok());
    assert!(delegate(&events, "write[event|stream]:/x/**").is_ok());
    assert!(
        delegate(&events, "write:/x/**").is_err(),
        "untyped is wider"
    );
    assert!(delegate(&events, "write[param]:/x/**").is_err());
    assert!(delegate(&events, "write[event|param]:/x/**").is_err());
    assert!(delegate(&events, "read:/x/**").is_err());

    let admin = grant("admin:/**");
    assert!(delegate(&admin, "write[timeline]:/t/**").is_ok());
}

/// A delegate who signs a widened type list by hand is caught.
#[test]
fn a_hand_signed_type_widening_is_rejected() {
    let mut child = delegate(&grant("write[event]:/x/**"), "write[event]:/x/**").unwrap();
    child.scopes = vec!["write[event|param]:/x/**".to_string()];
    child.signature = holder()
        .sign(&child.signable_payload().unwrap())
        .to_bytes()
        .to_vec();
    assert!(matches!(validate(&child), ValidationResult::Invalid(_)));
}
