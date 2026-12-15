//! Capability token types and operations
//!
//! Implements UCAN-inspired delegatable tokens where each token in a
//! delegation chain can only narrow (attenuate) scopes, never widen.

use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::error::{CapError, Result};
use clasp_core::security::{Action, Scope, SignalTypes};

/// A CLASP capability token.
///
/// Token format: `cap_<base64url(messagepack(CapabilityToken))>`
///
/// A token with no audience is a bearer token: whoever presents it to a relay
/// gets its scopes. A token with an audience is a grant to that key: the relay
/// refuses it when presented, and only the audience key can delegate from it
/// (see [`delegate`](Self::delegate)). Each delegation can only narrow the
/// grant's scopes, never widen them.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CapabilityToken {
    /// Token version (currently 1)
    pub version: u8,
    /// Issuer's public key (Ed25519, 32 bytes)
    pub issuer: Vec<u8>,
    /// The key this token is granted to. `None` makes it a bearer token that
    /// can be presented but not delegated; `Some` makes it a grant that can be
    /// delegated by that key but not presented.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audience: Option<Vec<u8>>,
    /// Scopes granted (same "action:pattern" format as existing CLASP scopes)
    pub scopes: Vec<String>,
    /// Expiration time (Unix timestamp, seconds)
    pub expires_at: u64,
    /// Unique nonce to prevent replay
    pub nonce: String,
    /// Proof chain: the ancestors this token was delegated from, root first
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub proofs: Vec<ProofLink>,
    /// Signature over the token payload (by issuer)
    #[serde(with = "serde_bytes")]
    pub signature: Vec<u8>,
    /// Who the token acts for (a user, device or service id), set by the
    /// root issuer and carried unchanged through every delegation. A relay
    /// uses it as the session's identity, for example in app-config write
    /// rules. `None` leaves the session without one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
}

/// A link in the proof/delegation chain: one ancestor token, minus its own
/// proofs (those are the links before it).
///
/// `issuer`, `scopes` and `signature` are all that tokens from before chain
/// verification carried. Such a link cannot be checked, so the validator
/// rejects it. The other fields complete the ancestor's signed payload; they
/// are omitted from the encoding when absent, so an old link encodes, and is
/// signed over, exactly as before.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProofLink {
    /// The parent token's issuer public key
    pub issuer: Vec<u8>,
    /// The parent token's scopes (for attenuation checking)
    pub scopes: Vec<String>,
    /// Signature of the parent token
    #[serde(with = "serde_bytes")]
    pub signature: Vec<u8>,
    /// The parent token's audience: the key that signed the next token
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audience: Option<Vec<u8>>,
    /// The parent token's expiration
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<u64>,
    /// The parent token's nonce
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nonce: Option<String>,
    /// The parent token's subject
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
}

/// Token prefix
pub const TOKEN_PREFIX: &str = "cap_";

impl CapabilityToken {
    /// Create and sign a new root capability token (no parent).
    pub fn create_root(
        signing_key: &SigningKey,
        scopes: Vec<String>,
        expires_at: u64,
        audience: Option<Vec<u8>>,
    ) -> Result<Self> {
        Self::create_root_with_subject(signing_key, scopes, expires_at, audience, None)
    }

    /// Create and sign a new root token that acts for `subject`. Every token
    /// delegated from it carries the same subject.
    pub fn create_root_with_subject(
        signing_key: &SigningKey,
        scopes: Vec<String>,
        expires_at: u64,
        audience: Option<Vec<u8>>,
        subject: Option<String>,
    ) -> Result<Self> {
        let issuer = signing_key.verifying_key().to_bytes().to_vec();
        let nonce = uuid::Uuid::new_v4().to_string();

        let mut token = Self {
            version: 1,
            issuer,
            audience,
            scopes,
            expires_at,
            nonce,
            proofs: vec![],
            signature: vec![],
            subject,
        };

        // Sign the token
        let payload = token.signable_payload()?;
        let signature = signing_key.sign(&payload);
        token.signature = signature.to_bytes().to_vec();

        Ok(token)
    }

    /// Delegate this grant to create a child with narrower scopes.
    ///
    /// `delegator_key` must be the key this token was granted to (its
    /// audience). A bearer token cannot be delegated: the child would carry
    /// the parent in full, so anyone holding the child could present the
    /// parent and its wider scopes. The child is a bearer token when
    /// `audience` is `None`, or a grant to that key.
    pub fn delegate(
        &self,
        delegator_key: &SigningKey,
        child_scopes: Vec<String>,
        expires_at: u64,
        audience: Option<Vec<u8>>,
    ) -> Result<Self> {
        let delegator = delegator_key.verifying_key().to_bytes().to_vec();
        match &self.audience {
            None => {
                return Err(CapError::InvalidProof(
                    "a bearer token cannot be delegated; issue it with an audience".to_string(),
                ))
            }
            Some(audience) if *audience != delegator => {
                return Err(CapError::InvalidProof(
                    "only the token's audience key can delegate it".to_string(),
                ))
            }
            Some(_) => {}
        }

        // Verify attenuation: child scopes must be subset of parent scopes.
        // See pentest CAP-02: Scope Attenuation Bypass, CAP-04: Proof Chain Manipulation
        for child_scope in &child_scopes {
            if !scope_within(child_scope, &self.scopes) {
                return Err(CapError::AttenuationViolation(format!(
                    "child scope '{}' not allowed by parent scopes {:?}",
                    child_scope, self.scopes
                )));
            }
        }

        // Child expiration cannot exceed parent
        let child_expires = expires_at.min(self.expires_at);

        let nonce = uuid::Uuid::new_v4().to_string();

        // Build proof chain: include all of parent's proofs + parent itself
        let mut proofs = self.proofs.clone();
        proofs.push(ProofLink {
            issuer: self.issuer.clone(),
            scopes: self.scopes.clone(),
            signature: self.signature.clone(),
            audience: self.audience.clone(),
            expires_at: Some(self.expires_at),
            nonce: Some(self.nonce.clone()),
            subject: self.subject.clone(),
        });

        let mut token = Self {
            version: 1,
            issuer: delegator,
            audience,
            scopes: child_scopes,
            expires_at: child_expires,
            nonce,
            proofs,
            signature: vec![],
            subject: self.subject.clone(),
        };

        let payload = token.signable_payload()?;
        let signature = delegator_key.sign(&payload);
        token.signature = signature.to_bytes().to_vec();

        Ok(token)
    }

    /// Verify this token's own signature (not its proof links: the
    /// validator checks those).
    pub fn verify_signature(&self) -> Result<()> {
        verify_ed25519(&self.issuer, &self.signable_payload()?, &self.signature)
    }

    /// Check if the token is expired
    pub fn is_expired(&self) -> bool {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        now > self.expires_at
    }

    /// Get the delegation chain depth.
    /// Chain depth is bounded at validation time. See pentest CAP-03: Chain Depth Bypass
    pub fn chain_depth(&self) -> usize {
        self.proofs.len()
    }

    /// Encode to the `cap_<base64>` wire format
    pub fn encode(&self) -> Result<String> {
        use base64::Engine;
        let bytes = rmp_serde::to_vec_named(self).map_err(|e| CapError::Encoding(e.to_string()))?;
        Ok(format!(
            "{}{}",
            TOKEN_PREFIX,
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(&bytes)
        ))
    }

    /// Decode from the `cap_<base64>` wire format
    pub fn decode(token: &str) -> Result<Self> {
        use base64::Engine;
        let encoded = token
            .strip_prefix(TOKEN_PREFIX)
            .ok_or_else(|| CapError::Encoding("missing cap_ prefix".to_string()))?;

        let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(encoded)
            .map_err(|e| CapError::Encoding(e.to_string()))?;

        rmp_serde::from_slice(&bytes).map_err(|e| CapError::Encoding(e.to_string()))
    }

    /// The bytes the issuer signs: every field except the signature.
    pub fn signable_payload(&self) -> Result<Vec<u8>> {
        SignableToken {
            version: self.version,
            issuer: &self.issuer,
            audience: self.audience.as_deref(),
            scopes: &self.scopes,
            expires_at: self.expires_at,
            nonce: &self.nonce,
            proofs: &self.proofs,
            subject: self.subject.as_deref(),
        }
        .encode()
    }
}

impl ProofLink {
    /// Whether the link carries the whole ancestor payload, so its signature
    /// can be checked. Links written before chain verification do not.
    pub fn is_complete(&self) -> bool {
        self.expires_at.is_some() && self.nonce.is_some()
    }

    /// The bytes the ancestor's issuer signed, given the links before this
    /// one (the ancestor's own proofs).
    pub fn signable_payload(&self, earlier: &[ProofLink]) -> Result<Vec<u8>> {
        let (Some(expires_at), Some(nonce)) = (self.expires_at, self.nonce.as_deref()) else {
            return Err(CapError::InvalidProof(
                "proof link predates chain verification; re-issue the token".to_string(),
            ));
        };
        SignableToken {
            version: 1,
            issuer: &self.issuer,
            audience: self.audience.as_deref(),
            scopes: &self.scopes,
            expires_at,
            nonce,
            proofs: earlier,
            subject: self.subject.as_deref(),
        }
        .encode()
    }

    /// Verify the ancestor's signature, given the links before this one.
    pub fn verify_signature(&self, earlier: &[ProofLink]) -> Result<()> {
        verify_ed25519(
            &self.issuer,
            &self.signable_payload(earlier)?,
            &self.signature,
        )
    }
}

/// Strict Ed25519 verification: rejects weak (small-order) keys and
/// non-canonical signatures, neither of which an honest signer produces.
fn verify_ed25519(public_key: &[u8], message: &[u8], signature: &[u8]) -> Result<()> {
    let key_bytes: &[u8; 32] = public_key
        .try_into()
        .map_err(|_| CapError::KeyError("invalid issuer key length".to_string()))?;
    let verifying_key =
        VerifyingKey::from_bytes(key_bytes).map_err(|e| CapError::KeyError(e.to_string()))?;
    let signature = Signature::from_bytes(
        signature
            .try_into()
            .map_err(|_| CapError::InvalidSignature)?,
    );
    verifying_key
        .verify_strict(message, &signature)
        .map_err(|_| CapError::InvalidSignature)
}

/// Signable portion of a token (excludes the signature itself)
#[derive(Serialize)]
struct SignableToken<'a> {
    version: u8,
    issuer: &'a [u8],
    audience: Option<&'a [u8]>,
    scopes: &'a [String],
    expires_at: u64,
    nonce: &'a str,
    proofs: &'a [ProofLink],
    #[serde(skip_serializing_if = "Option::is_none")]
    subject: Option<&'a str>,
}

impl SignableToken<'_> {
    fn encode(&self) -> Result<Vec<u8>> {
        rmp_serde::to_vec_named(self).map_err(|e| CapError::Encoding(e.to_string()))
    }
}

/// Whether `scope` grants nothing beyond what one of `parent_scopes` grants.
/// The single attenuation rule, used by [`CapabilityToken::delegate`] and by
/// the validator for every link of a chain.
///
/// `admin` covers every action. `write`, `read` and `federation` cover only
/// themselves: a write scope does not imply read, since the router allows
/// neither SUBSCRIBE nor GET with it. A write scope limited to signal types
/// covers only a subset of those types, and an unlimited write scope covers
/// any. Scopes that are not
/// CLASP scopes (custom actions) need the same action string.
pub fn scope_within(scope: &str, parent_scopes: &[String]) -> bool {
    let Some((child_action, child_pattern)) = scope.split_once(':') else {
        return false;
    };
    let child = Scope::parse(scope).ok();

    for parent in parent_scopes {
        let Some((parent_action, parent_pattern)) = parent.split_once(':') else {
            continue;
        };

        let action_ok = match (&child, Scope::parse(parent).ok()) {
            (_, Some(parent)) if parent.action() == Action::Admin => true,
            (Some(child), Some(parent)) => {
                child.action() == parent.action()
                    && signal_types_within(child.signal_types(), parent.signal_types())
            }
            _ => child_action == parent_action,
        };

        if action_ok && pattern_is_subset(child_pattern, parent_pattern) {
            return true;
        }
    }

    false
}

/// Whether a capability token may carry `scope`: a CLASP scope a router
/// parses (`read:/a/**`, `write[param]:/x`), or a custom action
/// (`deploy:prod`), which grants nothing on a router. A CLASP action with a
/// scope a router refuses, such as `write:**` or `read:lights`, is an
/// error: the token would grant nothing and say nothing about it.
pub fn check_scope(scope: &str) -> Result<()> {
    let refused = match Scope::parse(scope) {
        Ok(_) => return Ok(()),
        Err(e) => e,
    };
    let Some((action, _)) = scope.split_once(':') else {
        return Err(CapError::InvalidScope(format!(
            "'{scope}' is not in the form action:pattern"
        )));
    };
    let action = action.split_once('[').map_or(action, |(action, _)| action);
    if action.parse::<Action>().is_ok() {
        Err(CapError::InvalidScope(format!("'{scope}': {refused}")))
    } else {
        Ok(())
    }
}

/// `None` is every signal type.
fn signal_types_within(child: Option<SignalTypes>, parent: Option<SignalTypes>) -> bool {
    match (child, parent) {
        (_, None) => true,
        (Some(child), Some(parent)) => child.is_subset(parent),
        (None, Some(_)) => false,
    }
}

/// Check if `child` pattern is a subset of `parent` pattern: every address
/// `child` can match is one `parent` matches, by
/// [`Pattern::covers`](clasp_core::address::Pattern::covers), the rule the
/// router applies to the scopes. A parent of `/**` covers everything.
///
/// See pentest CAP-10: Pattern Wildcard Injection, PAT-04: pattern_is_subset Edge Cases
pub fn pattern_is_subset(child: &str, parent: &str) -> bool {
    child == parent
        || parent == "/**"
        || clasp_core::address::Pattern::compile(parent).is_ok_and(|p| p.covers(child))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::SigningKey;

    fn test_key() -> SigningKey {
        SigningKey::from_bytes(&[1u8; 32])
    }

    fn grant_to(key: &SigningKey) -> Option<Vec<u8>> {
        Some(key.verifying_key().to_bytes().to_vec())
    }

    fn future_timestamp() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs()
            + 3600
    }

    #[test]
    fn test_create_root_token() {
        let key = test_key();
        let token = CapabilityToken::create_root(
            &key,
            vec!["admin:/**".to_string()],
            future_timestamp(),
            None,
        )
        .unwrap();

        assert_eq!(token.version, 1);
        assert_eq!(token.scopes, vec!["admin:/**"]);
        assert!(token.proofs.is_empty());
        assert!(!token.signature.is_empty());
    }

    #[test]
    fn test_verify_signature() {
        let key = test_key();
        let token = CapabilityToken::create_root(
            &key,
            vec!["admin:/**".to_string()],
            future_timestamp(),
            None,
        )
        .unwrap();

        assert!(token.verify_signature().is_ok());
    }

    #[test]
    fn test_encode_decode() {
        let key = test_key();
        let token = CapabilityToken::create_root(
            &key,
            vec!["read:/**".to_string()],
            future_timestamp(),
            None,
        )
        .unwrap();

        let encoded = token.encode().unwrap();
        assert!(encoded.starts_with("cap_"));

        let decoded = CapabilityToken::decode(&encoded).unwrap();
        assert_eq!(decoded.scopes, token.scopes);
        assert_eq!(decoded.issuer, token.issuer);
    }

    #[test]
    fn test_delegation() {
        let root_key = test_key();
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

        assert_eq!(child.chain_depth(), 1);
        assert_eq!(child.scopes, vec!["write:/lights/**"]);
        assert!(child.verify_signature().is_ok());
    }

    #[test]
    fn test_attenuation_violation() {
        let root_key = test_key();
        let child_key = SigningKey::from_bytes(&[2u8; 32]);

        let root = CapabilityToken::create_root(
            &root_key,
            vec!["write:/lights/**".to_string()],
            future_timestamp(),
            grant_to(&child_key),
        )
        .unwrap();

        // Try to widen scope -- should fail
        let result = root.delegate(
            &child_key,
            vec!["write:/audio/**".to_string()],
            future_timestamp(),
            None,
        );
        assert!(result.is_err());
        assert!(matches!(
            result.unwrap_err(),
            CapError::AttenuationViolation(_)
        ));
    }

    #[test]
    fn test_expiration_clamped() {
        let root_key = test_key();
        let child_key = SigningKey::from_bytes(&[2u8; 32]);

        let root_expires = future_timestamp();
        let root = CapabilityToken::create_root(
            &root_key,
            vec!["admin:/**".to_string()],
            root_expires,
            grant_to(&child_key),
        )
        .unwrap();

        // Child tries to set expiration beyond parent's
        let child = root
            .delegate(
                &child_key,
                vec!["read:/**".to_string()],
                root_expires + 9999,
                None,
            )
            .unwrap();

        // Should be clamped to parent's expiration
        assert_eq!(child.expires_at, root_expires);
    }

    #[test]
    fn test_pattern_is_subset() {
        assert!(pattern_is_subset("/lights/room1/**", "/lights/**"));
        assert!(pattern_is_subset("/lights/room1", "/lights/**"));
        assert!(pattern_is_subset("/**", "/**"));
        assert!(!pattern_is_subset("/audio/**", "/lights/**"));
        assert!(!pattern_is_subset("/**", "/lights/**"));
        assert!(pattern_is_subset("/lights/1", "/lights/*"));
        // ** is wider than *, not a subset
        assert!(!pattern_is_subset("/lights/**", "/lights/*"));
        assert!(!pattern_is_subset("/**", "/*"));
        // A `**` in the middle of the parent stands for any depth there, not
        // for anything below it.
        assert!(pattern_is_subset("/a/x/b", "/a/**/b"));
        assert!(!pattern_is_subset("/a/x/c", "/a/**/b"));
        assert!(!pattern_is_subset("/a/**", "/a/**/b"));
        // A `**` inside a segment crosses segments, so `*` does not hold it.
        assert!(!pattern_is_subset("/a/x**", "/a/*"));
        assert!(pattern_is_subset("/a/x**", "/a/x**"));
    }

    #[test]
    fn scopes_a_router_refuses_are_caught_before_signing() {
        for good in [
            "read:/a/**",
            "write[param|event]:/x",
            "admin:/**",
            "deploy:prod",
        ] {
            assert!(check_scope(good).is_ok(), "{good}");
        }
        for bad in [
            "write:**",
            "read:lights",
            "write[nope]:/x",
            "admin",
            "federation:a/b",
        ] {
            assert!(
                matches!(check_scope(bad), Err(CapError::InvalidScope(_))),
                "{bad}"
            );
        }
    }

    /// `**` without a leading `/` is not a pattern a router accepts: the
    /// scope `write:**` grants nothing there, so it delegates nothing.
    /// It used to cover every child pattern.
    #[test]
    fn a_parent_scope_the_router_refuses_delegates_nothing() {
        assert!(!pattern_is_subset("/lights/**", "**"));
        assert!(!scope_within("write:/lights/1", &["write:**".to_string()]));
        assert!(scope_within("write:/lights/1", &["write:/**".to_string()]));
    }

    // --- Negative tests ---

    #[test]
    fn test_decode_malformed_base64() {
        let result = CapabilityToken::decode("cap_!!!invalid-base64!!!");
        assert!(result.is_err());
    }

    #[test]
    fn test_decode_missing_prefix() {
        let result = CapabilityToken::decode("not_a_cap_token");
        assert!(result.is_err());
    }

    #[test]
    fn test_decode_truncated_payload() {
        use base64::Engine;
        // Valid base64 but truncated msgpack payload
        let truncated = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode([0x92, 0x01]);
        let result = CapabilityToken::decode(&format!("cap_{}", truncated));
        assert!(result.is_err());
    }

    #[test]
    fn test_decode_corrupted_msgpack() {
        use base64::Engine;
        // Valid base64 but not valid msgpack for CapabilityToken
        let garbage =
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b"this is not msgpack");
        let result = CapabilityToken::decode(&format!("cap_{}", garbage));
        assert!(result.is_err());
    }

    #[test]
    fn test_signature_tampering() {
        let key = test_key();
        let mut token = CapabilityToken::create_root(
            &key,
            vec!["admin:/**".to_string()],
            future_timestamp(),
            None,
        )
        .unwrap();

        // Flip a bit in the signature
        token.signature[0] ^= 0xFF;
        assert!(token.verify_signature().is_err());
    }

    #[test]
    fn test_empty_scopes_delegation() {
        let root_key = test_key();
        let child_key = SigningKey::from_bytes(&[2u8; 32]);

        let root = CapabilityToken::create_root(
            &root_key,
            vec!["admin:/**".to_string()],
            future_timestamp(),
            grant_to(&child_key),
        )
        .unwrap();

        // Delegate with empty scopes — should succeed (empty is a subset of anything)
        let child = root
            .delegate(&child_key, vec![], future_timestamp(), None)
            .unwrap();
        assert!(child.scopes.is_empty());
        assert!(child.verify_signature().is_ok());
    }

    #[test]
    fn test_multi_hop_delegation() {
        let key_a = SigningKey::from_bytes(&[1u8; 32]);
        let key_b = SigningKey::from_bytes(&[2u8; 32]);
        let key_c = SigningKey::from_bytes(&[3u8; 32]);

        let root = CapabilityToken::create_root(
            &key_a,
            vec!["admin:/**".to_string()],
            future_timestamp(),
            grant_to(&key_b),
        )
        .unwrap();

        let child = root
            .delegate(
                &key_b,
                vec!["write:/lights/**".to_string()],
                future_timestamp(),
                grant_to(&key_c),
            )
            .unwrap();

        let grandchild = child
            .delegate(
                &key_c,
                vec!["write:/lights/room1/**".to_string()],
                future_timestamp(),
                None,
            )
            .unwrap();

        assert_eq!(grandchild.chain_depth(), 2);
        assert!(grandchild.verify_signature().is_ok());

        // Grandchild can't widen beyond child
        let result = child.delegate(
            &key_c,
            vec!["write:/audio/**".to_string()],
            future_timestamp(),
            None,
        );
        assert!(result.is_err());
    }
}
