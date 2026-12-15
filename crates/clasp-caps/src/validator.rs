//! Capability token validator for CLASP router integration
//!
//! Implements `TokenValidator` so capability tokens can be validated
//! alongside existing CPSK tokens via `ValidatorChain`.

use clasp_core::security::{Scope, TokenInfo, TokenValidator, ValidationResult};
use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::error::CapError;
use crate::token::{scope_within, CapabilityToken, TOKEN_PREFIX};

/// Validates CLASP capability tokens.
///
/// Integrates with `ValidatorChain` to support `cap_` prefixed tokens
/// alongside existing `cpsk_` and `ext_` tokens.
pub struct CapabilityValidator {
    /// Trusted root issuer public keys
    trust_anchors: Vec<Vec<u8>>,
    /// Maximum delegation chain depth
    max_depth: usize,
}

impl CapabilityValidator {
    /// Create a new capability validator.
    ///
    /// `trust_anchors` are the Ed25519 public keys of trusted root issuers.
    /// Only tokens whose delegation chain ultimately leads to a trust anchor
    /// will be accepted.
    pub fn new(trust_anchors: Vec<Vec<u8>>, max_depth: usize) -> Self {
        Self {
            trust_anchors,
            max_depth,
        }
    }

    /// Add a trust anchor (root issuer public key)
    pub fn add_trust_anchor(&mut self, public_key: Vec<u8>) {
        self.trust_anchors.push(public_key);
    }

    /// Validate a capability token. Returns it with its effective expiry:
    /// the earliest expiry along its chain.
    fn validate_token(
        &self,
        token_str: &str,
    ) -> std::result::Result<(CapabilityToken, u64), CapError> {
        let token = CapabilityToken::decode(token_str)?;

        if token.is_expired() {
            return Err(CapError::Expired);
        }

        if token.version != 1 {
            return Err(CapError::InvalidProof(format!(
                "unsupported token version {}",
                token.version
            )));
        }

        if token.chain_depth() > self.max_depth {
            return Err(CapError::ChainTooDeep {
                depth: token.chain_depth(),
                max: self.max_depth,
            });
        }

        // A token with an audience is a grant to that key. Its holder could
        // have read it out of any token delegated from it, so it is only
        // good as a proof link, never presented.
        if token.audience.is_some() {
            return Err(CapError::InvalidProof(
                "token is granted to a key; present a token that key delegated".to_string(),
            ));
        }

        token.verify_signature()?;

        let root_issuer = token
            .proofs
            .first()
            .map_or(&token.issuer, |link| &link.issuer);
        if !self
            .trust_anchors
            .iter()
            .any(|anchor| anchor == root_issuer)
        {
            return Err(CapError::UntrustedIssuer(hex::encode(root_issuer)));
        }

        // Walk the chain root first. Each link must be signed by its issuer,
        // granted to the key that signed the next token, and cover the next
        // token's scopes.
        let mut expires_at = token.expires_at;
        for (depth, link) in token.proofs.iter().enumerate() {
            link.verify_signature(&token.proofs[..depth])?;

            let (next_issuer, next_scopes, next_subject) = match token.proofs.get(depth + 1) {
                Some(next) => (&next.issuer, &next.scopes, &next.subject),
                None => (&token.issuer, &token.scopes, &token.subject),
            };
            if link.audience.as_ref() != Some(next_issuer) {
                return Err(CapError::InvalidProof(format!(
                    "the token at depth {} was not delegated by the key it was granted to",
                    depth + 1
                )));
            }
            // The subject is the root issuer's to set; a delegate cannot
            // claim to act for someone else.
            if *next_subject != link.subject {
                return Err(CapError::InvalidProof(format!(
                    "the token at depth {} changes the subject",
                    depth + 1
                )));
            }
            for scope in next_scopes {
                if !scope_within(scope, &link.scopes) {
                    return Err(CapError::AttenuationViolation(format!(
                        "scope '{}' at depth {} exceeds its parent",
                        scope,
                        depth + 1
                    )));
                }
            }
            // verify_signature succeeded, so the expiry is present.
            if let Some(link_expires) = link.expires_at {
                expires_at = expires_at.min(link_expires);
            }
        }

        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        if now > expires_at {
            return Err(CapError::Expired);
        }

        Ok((token, expires_at))
    }
}

/// Hex encoding helper (minimal, avoids a dependency)
mod hex {
    pub fn encode(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{:02x}", b)).collect()
    }
}

impl TokenValidator for CapabilityValidator {
    fn validate(&self, token: &str) -> ValidationResult {
        // Only handle cap_ tokens
        if !token.starts_with(TOKEN_PREFIX) {
            return ValidationResult::NotMyToken;
        }

        match self.validate_token(token) {
            Ok((cap_token, expires_at)) => {
                // Convert capability scopes to CLASP Scope objects
                // Scopes that are not CLASP scopes (custom actions) grant
                // nothing on a relay.
                let scopes: Vec<Scope> = cap_token
                    .scopes
                    .iter()
                    .filter_map(|s| Scope::parse(s).ok())
                    .collect();

                let expires_at = Some(clasp_core::security::from_unix_timestamp(expires_at));

                let mut metadata = HashMap::new();
                metadata.insert(
                    "chain_depth".to_string(),
                    cap_token.chain_depth().to_string(),
                );

                let info = TokenInfo {
                    token_id: cap_token.nonce.clone(),
                    subject: cap_token.subject.clone(),
                    scopes,
                    expires_at,
                    metadata,
                };

                ValidationResult::Valid(info)
            }
            Err(CapError::Expired) => ValidationResult::Expired,
            Err(e) => ValidationResult::Invalid(e.to_string()),
        }
    }

    fn name(&self) -> &str {
        "Capability"
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::token::CapabilityToken;
    use clasp_core::security::Action;
    use ed25519_dalek::SigningKey;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn future_timestamp() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs()
            + 3600
    }

    fn root_key() -> SigningKey {
        SigningKey::from_bytes(&[1u8; 32])
    }

    fn grant_to(key: &SigningKey) -> Option<Vec<u8>> {
        Some(key.verifying_key().to_bytes().to_vec())
    }

    fn make_validator() -> CapabilityValidator {
        let key = root_key();
        let pub_key = key.verifying_key().to_bytes().to_vec();
        CapabilityValidator::new(vec![pub_key], 5)
    }

    #[test]
    fn test_validate_root_token() {
        let validator = make_validator();
        let key = root_key();

        let token = CapabilityToken::create_root(
            &key,
            vec!["admin:/**".to_string()],
            future_timestamp(),
            None,
        )
        .unwrap();

        let encoded = token.encode().unwrap();
        match validator.validate(&encoded) {
            ValidationResult::Valid(info) => {
                assert!(!info.scopes.is_empty());
                assert!(info.has_scope(Action::Admin, "/anything"));
            }
            other => panic!("expected Valid, got {:?}", other),
        }
    }

    /// The largest expiry a token can carry. Converting it panicked.
    #[test]
    fn a_token_that_never_expires_validates() {
        let validator = make_validator();
        let token =
            CapabilityToken::create_root(&root_key(), vec!["read:/**".to_string()], u64::MAX, None)
                .unwrap();
        match validator.validate(&token.encode().unwrap()) {
            ValidationResult::Valid(info) => assert!(info.expires_at.is_some()),
            other => panic!("expected Valid, got {:?}", other),
        }
    }

    #[test]
    fn test_validate_delegated_token() {
        let validator = make_validator();
        let root_key = root_key();
        let child_key = SigningKey::from_bytes(&[2u8; 32]);

        let root = CapabilityToken::create_root(
            &root_key,
            vec!["admin:/**".to_string()],
            future_timestamp(),
            grant_to(&child_key),
        )
        .unwrap();

        let child = root
            .delegate(
                &child_key,
                vec!["write:/lights/**".to_string()],
                future_timestamp(),
                None,
            )
            .unwrap();

        let encoded = child.encode().unwrap();
        match validator.validate(&encoded) {
            ValidationResult::Valid(info) => {
                assert!(info.has_scope(Action::Write, "/lights/room1"));
                assert!(!info.has_scope(Action::Write, "/audio/channel1"));
            }
            other => panic!("expected Valid, got {:?}", other),
        }
    }

    #[test]
    fn test_reject_untrusted_issuer() {
        let validator = make_validator();
        let untrusted_key = SigningKey::from_bytes(&[99u8; 32]);

        let token = CapabilityToken::create_root(
            &untrusted_key,
            vec!["admin:/**".to_string()],
            future_timestamp(),
            None,
        )
        .unwrap();

        let encoded = token.encode().unwrap();
        match validator.validate(&encoded) {
            ValidationResult::Invalid(msg) => {
                assert!(msg.contains("untrusted"));
            }
            other => panic!("expected Invalid, got {:?}", other),
        }
    }

    #[test]
    fn test_not_my_token() {
        let validator = make_validator();
        match validator.validate("cpsk_something") {
            ValidationResult::NotMyToken => {}
            other => panic!("expected NotMyToken, got {:?}", other),
        }
    }

    #[test]
    fn test_expired_token() {
        let validator = make_validator();
        let key = root_key();

        // Create a token that's already expired
        let token = CapabilityToken::create_root(
            &key,
            vec!["admin:/**".to_string()],
            0, // Expired at epoch
            None,
        )
        .unwrap();

        let encoded = token.encode().unwrap();
        match validator.validate(&encoded) {
            ValidationResult::Expired => {}
            other => panic!("expected Expired, got {:?}", other),
        }
    }

    // --- Negative tests ---

    #[test]
    fn test_malformed_token_bad_base64() {
        let validator = make_validator();
        match validator.validate("cap_!!!not-valid-base64!!!") {
            ValidationResult::Invalid(msg) => {
                assert!(
                    msg.contains("encoding"),
                    "expected encoding error, got: {}",
                    msg
                );
            }
            other => panic!("expected Invalid, got {:?}", other),
        }
    }

    #[test]
    fn test_malformed_token_truncated() {
        let validator = make_validator();
        // Valid prefix + valid base64, but truncated msgpack
        use base64::Engine;
        let truncated = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode([0x92, 0x01, 0x02]);
        match validator.validate(&format!("cap_{}", truncated)) {
            ValidationResult::Invalid(_) => {}
            other => panic!("expected Invalid, got {:?}", other),
        }
    }

    #[test]
    fn test_signature_tampered_token() {
        let validator = make_validator();
        let key = root_key();

        let mut token = CapabilityToken::create_root(
            &key,
            vec!["admin:/**".to_string()],
            future_timestamp(),
            None,
        )
        .unwrap();

        // Tamper with signature
        token.signature[0] ^= 0xFF;
        let encoded = token.encode().unwrap();
        match validator.validate(&encoded) {
            ValidationResult::Invalid(msg) => {
                assert!(
                    msg.contains("signature"),
                    "expected signature error, got: {}",
                    msg
                );
            }
            other => panic!("expected Invalid, got {:?}", other),
        }
    }

    #[test]
    fn test_chain_depth_exceeds_max() {
        // Create a validator with max_depth = 1
        let key = root_key();
        let pub_key = key.verifying_key().to_bytes().to_vec();
        let validator = CapabilityValidator::new(vec![pub_key], 1);

        let key_b = SigningKey::from_bytes(&[2u8; 32]);
        let key_c = SigningKey::from_bytes(&[3u8; 32]);

        let root = CapabilityToken::create_root(
            &key,
            vec!["admin:/**".to_string()],
            future_timestamp(),
            grant_to(&key_b),
        )
        .unwrap();

        let child = root
            .delegate(
                &key_b,
                vec!["write:/**".to_string()],
                future_timestamp(),
                grant_to(&key_c),
            )
            .unwrap();

        let grandchild = child
            .delegate(
                &key_c,
                vec!["write:/lights/**".to_string()],
                future_timestamp(),
                None,
            )
            .unwrap();

        // grandchild has chain_depth 2, which exceeds max_depth 1
        let encoded = grandchild.encode().unwrap();
        match validator.validate(&encoded) {
            ValidationResult::Invalid(msg) => {
                assert!(
                    msg.contains("deep") || msg.contains("chain"),
                    "expected chain depth error, got: {}",
                    msg
                );
            }
            other => panic!("expected Invalid, got {:?}", other),
        }
    }

    #[test]
    fn test_multiple_trust_anchors() {
        let key_a = root_key();
        let key_b = SigningKey::from_bytes(&[42u8; 32]);

        let pub_a = key_a.verifying_key().to_bytes().to_vec();
        let pub_b = key_b.verifying_key().to_bytes().to_vec();

        let validator = CapabilityValidator::new(vec![pub_a, pub_b], 5);

        // Token from anchor A
        let token_a = CapabilityToken::create_root(
            &key_a,
            vec!["admin:/**".to_string()],
            future_timestamp(),
            None,
        )
        .unwrap();
        let encoded_a = token_a.encode().unwrap();
        assert!(matches!(
            validator.validate(&encoded_a),
            ValidationResult::Valid(_)
        ));

        // Token from anchor B
        let token_b = CapabilityToken::create_root(
            &key_b,
            vec!["read:/**".to_string()],
            future_timestamp(),
            None,
        )
        .unwrap();
        let encoded_b = token_b.encode().unwrap();
        assert!(matches!(
            validator.validate(&encoded_b),
            ValidationResult::Valid(_)
        ));

        // Token from untrusted anchor C
        let key_c = SigningKey::from_bytes(&[99u8; 32]);
        let token_c = CapabilityToken::create_root(
            &key_c,
            vec!["admin:/**".to_string()],
            future_timestamp(),
            None,
        )
        .unwrap();
        let encoded_c = token_c.encode().unwrap();
        assert!(matches!(
            validator.validate(&encoded_c),
            ValidationResult::Invalid(_)
        ));
    }
}
