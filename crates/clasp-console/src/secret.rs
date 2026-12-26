//! Random tokens and how they are compared: only their hash is kept, and
//! hashes are compared in constant time.

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use rand::RngCore;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

/// A new token of 32 random bytes, URL-safe.
pub(crate) fn token() -> String {
    let mut bytes = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

/// What is kept of a token.
pub(crate) fn digest(token: &str) -> [u8; 32] {
    Sha256::digest(token.as_bytes()).into()
}

/// Whether `token` is the one `kept` was made from.
pub(crate) fn matches(token: &str, kept: &[u8; 32]) -> bool {
    digest(token).ct_eq(kept).into()
}

/// SHA-256 of `bytes` as lowercase hex.
pub(crate) fn hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_long_random_and_matched_by_digest() {
        let a = token();
        let b = token();
        assert_ne!(a, b);
        assert_eq!(a.len(), 43);
        let kept = digest(&a);
        assert!(matches(&a, &kept));
        assert!(!matches(&b, &kept));
        assert_eq!(hex(b"").len(), 64);
    }
}
