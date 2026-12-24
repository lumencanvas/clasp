//! Private scalars of the wrong length are errors, not panics, and are not
//! padded into some other key.

use clasp_crypto::primitives::{derive_shared_key, generate_ecdh_key_pair, sign};
use clasp_crypto::wire::jwk_to_signing_key;

#[test]
fn a_short_or_long_private_key_is_an_error() {
    let peer = generate_ecdh_key_pair();
    for len in [0usize, 24, 31, 33] {
        let key = vec![7u8; len];
        assert!(sign(&key, b"x").is_err(), "sign with {len} bytes");
        assert!(
            derive_shared_key(&key, &peer.public_key, None).is_err(),
            "derive with {len} bytes"
        );
    }
}

#[test]
fn a_jwk_with_a_short_scalar_is_refused() {
    // 31 bytes of d, base64url.
    let jwk = serde_json::json!({ "kty": "EC", "crv": "P-256", "d": "BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBw" });
    assert!(jwk_to_signing_key(&jwk).is_err());
}
