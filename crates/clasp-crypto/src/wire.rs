//! Wire format v2 of the E2E protocol: what is signed, what is
//! authenticated, and how a password gate proves knowledge of the password.
//! The JS implementation (`@clasp-to/crypto`) builds the same bytes; the
//! shared vectors in `tests/vectors/e2e-v2.json` check both.
//!
//! Every signed or authenticated input is the UTF-8 of a JSON array whose
//! first element is [`TAG`] and second the message kind, so inputs of
//! different kinds never collide and field boundaries are unambiguous.

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Key, Nonce};
use base64::engine::general_purpose::{STANDARD as B64, URL_SAFE_NO_PAD as B64URL};
use base64::Engine;
use hmac::{Hmac, Mac};
use rand::RngCore;
use sha2::Sha256;

use crate::error::{CryptoError, Result};

/// Version of envelopes and key exchange messages this module builds.
pub const WIRE_VERSION: u32 = 2;

/// First element of every signed or authenticated input.
pub const TAG: &str = "clasp-e2e-v2";

/// HKDF info for the password proof key.
const PROOF_INFO: &[u8] = b"clasp-e2e-v2-proof";

fn input(fields: &[serde_json::Value]) -> Vec<u8> {
    serde_json::to_vec(fields).expect("a JSON array of strings and integers serializes")
}

/// What a public key announcement signs. `proof` is `None` when computing
/// the password proof itself, and the proof (or empty) when signing.
pub fn announce_input(
    base_path: &str,
    peer_id: &str,
    timestamp: u64,
    ecdh_fingerprint: &str,
    proof: Option<&str>,
) -> Vec<u8> {
    let mut fields = vec![
        TAG.into(),
        "announce".into(),
        base_path.into(),
        peer_id.into(),
        timestamp.into(),
        ecdh_fingerprint.into(),
    ];
    if let Some(proof) = proof {
        fields.push(proof.into());
    }
    input(&fields)
}

/// What a key exchange message signs: the room, both ends, the time, the
/// sender's ECDH key, and the encrypted group key.
#[allow(clippy::too_many_arguments)]
pub fn keyex_input(
    base_path: &str,
    from_id: &str,
    to_id: &str,
    timestamp: u64,
    ecdh_fingerprint: &str,
    iv_b64: &str,
    encrypted_key_b64: &str,
) -> Vec<u8> {
    input(&[
        TAG.into(),
        "keyex".into(),
        base_path.into(),
        from_id.into(),
        to_id.into(),
        timestamp.into(),
        ecdh_fingerprint.into(),
        iv_b64.into(),
        encrypted_key_b64.into(),
    ])
}

/// Additional authenticated data of an envelope: the address it is
/// written to and its sender, so a ciphertext cannot be moved to another
/// address or attributed to another member.
pub fn envelope_aad(address: &str, from: &str) -> Vec<u8> {
    input(&[TAG.into(), "envelope".into(), address.into(), from.into()])
}

/// Additional authenticated data of a group key sealed for one peer.
pub fn keyex_aad(base_path: &str, from_id: &str, to_id: &str) -> Vec<u8> {
    input(&[
        TAG.into(),
        "sealed-key".into(),
        base_path.into(),
        from_id.into(),
        to_id.into(),
    ])
}

/// AES-256-GCM with additional authenticated data. Returns (ciphertext, iv).
pub fn encrypt_aad(key: &[u8], plaintext: &[u8], aad: &[u8]) -> Result<(Vec<u8>, Vec<u8>)> {
    let mut iv = [0u8; 12];
    rand::rngs::OsRng.fill_bytes(&mut iv);
    let ciphertext = encrypt_aad_with_iv(key, plaintext, aad, &iv)?;
    Ok((ciphertext, iv.to_vec()))
}

/// [`encrypt_aad`] with a given IV, for test vectors. Never reuse an IV.
pub fn encrypt_aad_with_iv(key: &[u8], plaintext: &[u8], aad: &[u8], iv: &[u8]) -> Result<Vec<u8>> {
    let cipher = cipher(key)?;
    if iv.len() != 12 {
        return Err(CryptoError::InvalidKey("IV must be 12 bytes".into()));
    }
    cipher
        .encrypt(
            Nonce::from_slice(iv),
            Payload {
                msg: plaintext,
                aad,
            },
        )
        .map_err(|e| CryptoError::EncryptionFailed(e.to_string()))
}

/// Decrypt AES-256-GCM with additional authenticated data.
pub fn decrypt_aad(key: &[u8], ciphertext: &[u8], iv: &[u8], aad: &[u8]) -> Result<Vec<u8>> {
    let cipher = cipher(key)?;
    if iv.len() != 12 {
        return Err(CryptoError::InvalidKey("IV must be 12 bytes".into()));
    }
    cipher
        .decrypt(
            Nonce::from_slice(iv),
            Payload {
                msg: ciphertext,
                aad,
            },
        )
        .map_err(|e| CryptoError::DecryptionFailed(e.to_string()))
}

fn cipher(key: &[u8]) -> Result<Aes256Gcm> {
    if key.len() != 32 {
        return Err(CryptoError::InvalidKey("AES key must be 32 bytes".into()));
    }
    Ok(Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(key)))
}

/// Password proof over an announcement: HMAC-SHA256 keyed by
/// HKDF-SHA256(password hash, info `clasp-e2e-v2-proof`), over the
/// announcement's signing input without the proof, base64. It changes with
/// every announcement (new timestamp, new ECDH key), so a copied proof
/// does not pass for a later one, and the password hash is never sent.
pub fn password_proof(password_hash: &str, announce_input_without_proof: &[u8]) -> String {
    let mut key = [0u8; 32];
    hkdf::Hkdf::<Sha256>::new(Some(&[0u8; 32]), password_hash.as_bytes())
        .expand(PROOF_INFO, &mut key)
        .expect("32 bytes is a valid HKDF-SHA256 output length");
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(&key).expect("HMAC takes any key length");
    mac.update(announce_input_without_proof);
    B64.encode(mac.finalize().into_bytes())
}

/// A P-256 signing (identity) private key as a JWK, as WebCrypto exports
/// an extractable ECDSA private key.
pub fn signing_key_to_jwk(private_key: &[u8]) -> Result<serde_json::Value> {
    let signing = p256::ecdsa::SigningKey::from_bytes(private_key.into())
        .map_err(|e| CryptoError::InvalidKey(format!("invalid signing key: {e}")))?;
    let point = signing.verifying_key().to_encoded_point(false);
    let public = point.as_bytes();
    Ok(serde_json::json!({
        "crv": "P-256",
        "d": B64URL.encode(private_key),
        "ext": true,
        "key_ops": ["sign"],
        "kty": "EC",
        "x": B64URL.encode(&public[1..33]),
        "y": B64URL.encode(&public[33..65]),
    }))
}

/// The private scalar of a P-256 signing key JWK.
pub fn jwk_to_signing_key(jwk: &serde_json::Value) -> Result<Vec<u8>> {
    let d = jwk
        .get("d")
        .and_then(|v| v.as_str())
        .ok_or_else(|| CryptoError::InvalidKey("JWK missing 'd' field".into()))?;
    let d = B64URL
        .decode(d)
        .map_err(|e| CryptoError::InvalidKey(format!("invalid JWK d: {e}")))?;
    p256::ecdsa::SigningKey::from_bytes(d.as_slice().into())
        .map_err(|e| CryptoError::InvalidKey(format!("invalid signing key: {e}")))?;
    Ok(d)
}

/// The public half of a signing key JWK, without the private scalar.
pub fn public_jwk(jwk: &serde_json::Value) -> serde_json::Value {
    serde_json::json!({
        "crv": jwk.get("crv").cloned().unwrap_or(serde_json::Value::Null),
        "ext": true,
        "key_ops": ["verify"],
        "kty": jwk.get("kty").cloned().unwrap_or(serde_json::Value::Null),
        "x": jwk.get("x").cloned().unwrap_or(serde_json::Value::Null),
        "y": jwk.get("y").cloned().unwrap_or(serde_json::Value::Null),
    })
}
