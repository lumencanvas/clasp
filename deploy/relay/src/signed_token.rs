//! Signed session tokens for a relay cluster.
//!
//! A CPSK token issued by `--auth-port` lives in the memory of the pod that
//! issued it, so another pod does not know it. A signed token carries its
//! user id, scopes and expiry, signed with an Ed25519 key. Every pod started
//! with the same key accepts it without a shared store, and it survives a
//! pod restart.
//!
//! Format: `rtk_<payload>.<signature>`, both base64url without padding. The
//! payload is JSON and the signature covers the decoded payload bytes.
//!
//! Unlike capability tokens, a signed token names its user, which the app
//! config's write rules and snapshot filters need, and it cannot be
//! delegated. It cannot be revoked either: it stays valid until it expires,
//! so every token has an expiry. With `--token-audience` a relay issues
//! tokens naming that audience and accepts only those, so relays that share
//! a key (by design or by mistake) do not accept each other's tokens.

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use clasp_core::security::{Scope, TokenInfo, TokenValidator, ValidationResult};
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Prefix of a signed token.
pub const PREFIX: &str = "rtk_";

/// Longest token the validator decodes. Real tokens are a few hundred bytes.
const MAX_TOKEN_LEN: usize = 16 * 1024;

#[derive(Serialize, Deserialize)]
struct Claims {
    /// Format version, 1.
    v: u8,
    /// Token id, random.
    jti: String,
    /// User id.
    sub: String,
    /// Scopes, as "action:pattern".
    scopes: Vec<String>,
    /// Expiry, Unix seconds. A token without one (0) is refused.
    exp: u64,
    /// The relay deployment the token is for (`--token-audience`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    aud: Option<String>,
}

/// Issues signed tokens.
pub struct TokenSigner {
    key: SigningKey,
    audience: Option<String>,
}

impl TokenSigner {
    pub fn new(key: SigningKey) -> Self {
        Self {
            key,
            audience: None,
        }
    }

    /// Name `audience` in every token issued.
    pub fn with_audience(mut self, audience: Option<String>) -> Self {
        self.audience = audience;
        self
    }

    /// The public key that verifies this signer's tokens.
    pub fn verifying_key(&self) -> VerifyingKey {
        self.key.verifying_key()
    }

    /// Issue a token for `subject` with `scopes`, valid for `lifetime`.
    pub fn issue(&self, subject: &str, scopes: &[Scope], lifetime: Duration) -> String {
        let exp = SystemTime::now()
            .checked_add(lifetime)
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs().max(1))
            .unwrap_or(u64::MAX);
        let claims = Claims {
            v: 1,
            jti: uuid::Uuid::new_v4().simple().to_string(),
            sub: subject.to_string(),
            scopes: scopes.iter().map(|s| s.to_string()).collect(),
            exp,
            aud: self.audience.clone(),
        };
        let payload = serde_json::to_vec(&claims).expect("claims serialize");
        let signature = self.key.sign(&payload);
        format!(
            "{}{}.{}",
            PREFIX,
            URL_SAFE_NO_PAD.encode(&payload),
            URL_SAFE_NO_PAD.encode(signature.to_bytes())
        )
    }
}

/// Accepts tokens signed by any of its keys.
pub struct SignedTokenValidator {
    keys: Vec<VerifyingKey>,
    audience: Option<String>,
}

impl SignedTokenValidator {
    pub fn new(keys: Vec<VerifyingKey>) -> Self {
        Self {
            keys,
            audience: None,
        }
    }

    /// Accept only tokens that name `audience`. Without one, any audience.
    pub fn with_audience(mut self, audience: Option<String>) -> Self {
        self.audience = audience;
        self
    }

    fn check(&self, token: &str) -> Result<Claims, String> {
        if token.len() > MAX_TOKEN_LEN {
            return Err("token too long".into());
        }
        let body = &token[PREFIX.len()..];
        let (payload_b64, sig_b64) = body.split_once('.').ok_or("malformed token")?;
        let payload = URL_SAFE_NO_PAD
            .decode(payload_b64)
            .map_err(|_| "malformed token payload")?;
        let sig_bytes: [u8; 64] = URL_SAFE_NO_PAD
            .decode(sig_b64)
            .ok()
            .and_then(|b| b.try_into().ok())
            .ok_or("malformed token signature")?;
        let signature = Signature::from_bytes(&sig_bytes);
        if !self
            .keys
            .iter()
            .any(|k| k.verify(&payload, &signature).is_ok())
        {
            return Err("bad signature".into());
        }
        let claims: Claims =
            serde_json::from_slice(&payload).map_err(|_| "malformed token claims")?;
        if claims.v != 1 {
            return Err(format!("unsupported token version {}", claims.v));
        }
        Ok(claims)
    }
}

impl TokenValidator for SignedTokenValidator {
    fn validate(&self, token: &str) -> ValidationResult {
        if !token.starts_with(PREFIX) {
            return ValidationResult::NotMyToken;
        }
        let claims = match self.check(token) {
            Ok(c) => c,
            Err(e) => return ValidationResult::Invalid(e),
        };
        if claims.exp == 0 {
            return ValidationResult::Invalid("token has no expiry".into());
        }
        if let Some(audience) = &self.audience {
            if claims.aud.as_ref() != Some(audience) {
                return ValidationResult::Invalid("token is for another audience".into());
            }
        }
        let expires_at = UNIX_EPOCH.checked_add(Duration::from_secs(claims.exp));
        if expires_at.is_some_and(|t| SystemTime::now() >= t) {
            return ValidationResult::Expired;
        }
        let mut scopes = Vec::with_capacity(claims.scopes.len());
        for s in &claims.scopes {
            match Scope::parse(s) {
                Ok(scope) => scopes.push(scope),
                Err(_) => return ValidationResult::Invalid(format!("bad scope {:?}", s)),
            }
        }
        ValidationResult::Valid(TokenInfo {
            token_id: claims.jti,
            subject: Some(claims.sub),
            scopes,
            expires_at,
            metadata: HashMap::new(),
        })
    }

    fn name(&self) -> &str {
        "Signed"
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

/// Read an Ed25519 signing key from a file of 64 hex characters, the format
/// `clasp key generate --out` writes.
pub fn read_signing_key(path: &Path) -> anyhow::Result<SigningKey> {
    let contents = std::fs::read_to_string(path)
        .map_err(|e| anyhow::anyhow!("cannot read signing key {}: {}", path.display(), e))?;
    let bytes = decode_hex_key(contents.trim()).ok_or_else(|| {
        anyhow::anyhow!(
            "signing key {} must hold 64 hex characters (create one with `clasp key generate --out <file>`)",
            path.display()
        )
    })?;
    Ok(SigningKey::from_bytes(&bytes))
}

/// Read a key that verifies tokens: a signing key file (64 hex characters,
/// its public half is used) or a public key file (32 raw bytes).
pub fn read_verifying_key(path: &Path) -> anyhow::Result<VerifyingKey> {
    let raw = std::fs::read(path)
        .map_err(|e| anyhow::anyhow!("cannot read key {}: {}", path.display(), e))?;
    if let Some(bytes) = std::str::from_utf8(&raw)
        .ok()
        .and_then(|s| decode_hex_key(s.trim()))
    {
        tracing::warn!(
            "{} holds a private signing key, but verifying needs only the public key; \
             write that as 32 raw bytes (clasp key show <key> | xxd -r -p > key.pub) and keep \
             the private key off this host",
            path.display()
        );
        return Ok(SigningKey::from_bytes(&bytes).verifying_key());
    }
    let bytes: [u8; 32] = raw.try_into().map_err(|_| {
        anyhow::anyhow!(
            "key {} must hold 64 hex characters (signing key) or 32 raw bytes (public key)",
            path.display()
        )
    })?;
    VerifyingKey::from_bytes(&bytes)
        .map_err(|e| anyhow::anyhow!("key {} is not a valid public key: {}", path.display(), e))
}

fn decode_hex_key(s: &str) -> Option<[u8; 32]> {
    if s.len() != 64 || !s.is_ascii() {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use clasp_core::security::Action;

    const HOUR: Duration = Duration::from_secs(3600);

    fn key(seed: u8) -> SigningKey {
        SigningKey::from_bytes(&[seed; 32])
    }

    fn scopes() -> Vec<Scope> {
        vec![
            Scope::new(Action::Read, "/chat/**").unwrap(),
            Scope::new(Action::Write, "/chat/user/u1/**").unwrap(),
        ]
    }

    #[test]
    fn a_token_from_one_signer_is_accepted_by_any_validator_with_its_key() {
        let signer = TokenSigner::new(key(1));
        let token = signer.issue("u1", &scopes(), Duration::from_secs(60));
        // Another pod: its own validator, built from the same key.
        let other_pod = SignedTokenValidator::new(vec![key(1).verifying_key()]);
        match other_pod.validate(&token) {
            ValidationResult::Valid(info) => {
                assert_eq!(info.subject.as_deref(), Some("u1"));
                let got: Vec<String> = info.scopes.iter().map(|s| s.to_string()).collect();
                assert_eq!(got, ["read:/chat/**", "write:/chat/user/u1/**"]);
                let left = info
                    .expires_at
                    .unwrap()
                    .duration_since(SystemTime::now())
                    .unwrap();
                assert!(left <= Duration::from_secs(60) && left > Duration::from_secs(50));
            }
            other => panic!("expected Valid, got {:?}", other),
        }
    }

    #[test]
    fn a_token_signed_with_another_key_is_invalid() {
        let token = TokenSigner::new(key(2)).issue("u1", &scopes(), HOUR);
        let v = SignedTokenValidator::new(vec![key(1).verifying_key()]);
        assert!(matches!(v.validate(&token), ValidationResult::Invalid(_)));
    }

    #[test]
    fn any_listed_key_verifies_so_keys_can_be_rotated() {
        let v = SignedTokenValidator::new(vec![key(1).verifying_key(), key(2).verifying_key()]);
        let old = TokenSigner::new(key(1)).issue("u1", &scopes(), HOUR);
        let new = TokenSigner::new(key(2)).issue("u1", &scopes(), HOUR);
        assert!(matches!(v.validate(&old), ValidationResult::Valid(_)));
        assert!(matches!(v.validate(&new), ValidationResult::Valid(_)));
    }

    #[test]
    fn a_changed_claim_breaks_the_signature() {
        let signer = TokenSigner::new(key(1));
        let token = signer.issue("u1", &scopes(), HOUR);
        let (payload_b64, sig) = token[PREFIX.len()..].split_once('.').unwrap();
        let claims = String::from_utf8(URL_SAFE_NO_PAD.decode(payload_b64).unwrap()).unwrap();
        let forged = claims.replace("/chat/user/u1/**", "/**");
        assert_ne!(forged, claims);
        let forged = format!("{}{}.{}", PREFIX, URL_SAFE_NO_PAD.encode(forged), sig);
        let v = SignedTokenValidator::new(vec![key(1).verifying_key()]);
        assert!(matches!(v.validate(&forged), ValidationResult::Invalid(_)));
    }

    #[test]
    fn an_expired_token_reports_expired() {
        let signer = TokenSigner::new(key(1));
        let claims = Claims {
            v: 1,
            jti: "x".into(),
            sub: "u1".into(),
            scopes: vec!["read:/**".into()],
            exp: 1,
            aud: None,
        };
        let payload = serde_json::to_vec(&claims).unwrap();
        let sig = signer.key.sign(&payload);
        let token = format!(
            "{}{}.{}",
            PREFIX,
            URL_SAFE_NO_PAD.encode(&payload),
            URL_SAFE_NO_PAD.encode(sig.to_bytes())
        );
        let v = SignedTokenValidator::new(vec![key(1).verifying_key()]);
        assert!(matches!(v.validate(&token), ValidationResult::Expired));
    }

    /// Sign `claims` as `signer` would.
    fn sign(signer: &TokenSigner, claims: &Claims) -> String {
        let payload = serde_json::to_vec(claims).unwrap();
        let sig = signer.key.sign(&payload);
        format!(
            "{}{}.{}",
            PREFIX,
            URL_SAFE_NO_PAD.encode(&payload),
            URL_SAFE_NO_PAD.encode(sig.to_bytes())
        )
    }

    #[test]
    fn a_token_without_expiry_is_refused() {
        let signer = TokenSigner::new(key(1));
        let claims = Claims {
            v: 1,
            jti: "x".into(),
            sub: "u1".into(),
            scopes: vec!["read:/**".into()],
            exp: 0,
            aud: None,
        };
        let v = SignedTokenValidator::new(vec![key(1).verifying_key()]);
        assert!(matches!(v.validate(&sign(&signer, &claims)), ValidationResult::Invalid(_)));
    }

    #[test]
    fn a_relay_with_an_audience_takes_only_tokens_for_it() {
        let ours = TokenSigner::new(key(1)).with_audience(Some("site-a".into()));
        let theirs = TokenSigner::new(key(1)).with_audience(Some("site-b".into()));
        let none = TokenSigner::new(key(1));
        let v = SignedTokenValidator::new(vec![key(1).verifying_key()])
            .with_audience(Some("site-a".into()));
        let valid = |t: String| matches!(v.validate(&t), ValidationResult::Valid(_));
        assert!(valid(ours.issue("u1", &scopes(), HOUR)));
        assert!(!valid(theirs.issue("u1", &scopes(), HOUR)));
        assert!(!valid(none.issue("u1", &scopes(), HOUR)));

        // Without an audience of its own a relay takes any.
        let any = SignedTokenValidator::new(vec![key(1).verifying_key()]);
        assert!(matches!(
            any.validate(&theirs.issue("u1", &scopes(), HOUR)),
            ValidationResult::Valid(_)
        ));
    }

    #[test]
    fn other_tokens_and_garbage_are_handled() {
        let v = SignedTokenValidator::new(vec![key(1).verifying_key()]);
        assert!(matches!(
            v.validate("cpsk_abc"),
            ValidationResult::NotMyToken
        ));
        for bad in [
            "rtk_",
            "rtk_abc",
            "rtk_abc.def",
            "rtk_.",
            "rtk_\u{e9}\u{e9}.x",
        ] {
            assert!(
                matches!(v.validate(bad), ValidationResult::Invalid(_)),
                "{bad:?}"
            );
        }
        let long = format!("rtk_{}", "A".repeat(MAX_TOKEN_LEN));
        assert!(matches!(v.validate(&long), ValidationResult::Invalid(_)));
    }

    #[test]
    fn key_files_in_both_formats_are_read() {
        let dir = std::env::temp_dir().join(format!("rtk-keys-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let hex: String = [7u8; 32].iter().map(|b| format!("{:02x}", b)).collect();
        let signing = dir.join("signing.key");
        std::fs::write(&signing, format!("{}\n", hex)).unwrap();
        let public = dir.join("public.key");
        std::fs::write(&public, key(7).verifying_key().to_bytes()).unwrap();
        let bad = dir.join("bad.key");
        std::fs::write(&bad, "nope").unwrap();

        assert_eq!(read_signing_key(&signing).unwrap().to_bytes(), [7u8; 32]);
        assert_eq!(
            read_verifying_key(&signing).unwrap(),
            key(7).verifying_key()
        );
        assert_eq!(read_verifying_key(&public).unwrap(), key(7).verifying_key());
        assert!(read_signing_key(&public).is_err());
        assert!(read_signing_key(&bad).is_err());
        assert!(read_verifying_key(&bad).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
