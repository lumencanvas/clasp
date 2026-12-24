//! Building and checking signed announcements and key exchange messages
//! (wire v2). Pure functions over keys; the session decides what to trust.

use base64::{engine::general_purpose::STANDARD as B64, Engine};
use zeroize::Zeroizing;

use crate::error::{CryptoError, Result};
use crate::primitives;
use crate::types::{ECDHKeyPair, KeyExchangeMessage, PublicKeyAnnouncement};
use crate::wire::{self, WIRE_VERSION};

/// An identity's long-lived signing key.
pub(crate) struct Identity {
    pub private_key: Zeroizing<Vec<u8>>,
    /// Public half as a JWK, sent with every signed message.
    pub public_jwk: serde_json::Value,
}

impl Identity {
    pub fn generate() -> Result<Self> {
        let pair = primitives::generate_signing_key_pair();
        Self::from_private(&pair.private_key)
    }

    pub fn from_private(private_key: &[u8]) -> Result<Self> {
        let jwk = wire::signing_key_to_jwk(private_key)?;
        Ok(Self {
            private_key: Zeroizing::new(private_key.to_vec()),
            public_jwk: wire::public_jwk(&jwk),
        })
    }

    fn sign(&self, input: &[u8]) -> Result<String> {
        Ok(B64.encode(primitives::sign(&self.private_key, input)?))
    }
}

fn verify_signature(identity_jwk: &serde_json::Value, input: &[u8], sig_b64: &str) -> Result<()> {
    let public = primitives::jwk_to_public_key(identity_jwk)?;
    let sig = B64
        .decode(sig_b64)
        .map_err(|e| CryptoError::VerificationFailed(format!("invalid signature: {e}")))?;
    if sig.len() != 64 || !primitives::verify(&public, input, &sig)? {
        return Err(CryptoError::VerificationFailed("bad signature".into()));
    }
    Ok(())
}

fn check_proof(password_hash: Option<&str>, input: &[u8], proof: Option<&str>) -> Result<()> {
    let Some(hash) = password_hash else {
        return Ok(());
    };
    let expected = wire::password_proof(hash, input);
    match proof {
        Some(p) if primitives::constant_time_eq(p.as_bytes(), expected.as_bytes()) => Ok(()),
        _ => Err(CryptoError::VerificationFailed(
            "missing or wrong password proof".into(),
        )),
    }
}

fn check_version(v: u8, what: &str) -> Result<()> {
    if u32::from(v) != WIRE_VERSION {
        return Err(CryptoError::VerificationFailed(format!(
            "unsupported {what} version {v}"
        )));
    }
    Ok(())
}

/// A signed announcement of `ecdh_public_jwk` by `peer_id`.
pub(crate) fn announcement(
    base_path: &str,
    peer_id: &str,
    identity: &Identity,
    ecdh_public_jwk: serde_json::Value,
    timestamp: u64,
    password_hash: Option<&str>,
) -> Result<PublicKeyAnnouncement> {
    let fp = primitives::fingerprint_jwk(&ecdh_public_jwk);
    let proof = password_hash.map(|hash| {
        wire::password_proof(
            hash,
            &wire::announce_input(base_path, peer_id, timestamp, &fp, None),
        )
    });
    let input = wire::announce_input(
        base_path,
        peer_id,
        timestamp,
        &fp,
        Some(proof.as_deref().unwrap_or("")),
    );
    Ok(PublicKeyAnnouncement {
        v: WIRE_VERSION as u8,
        public_key: ecdh_public_jwk,
        identity_key: identity.public_jwk.clone(),
        timestamp,
        proof,
        sig: identity.sign(&input)?,
    })
}

/// Check an announcement's version, signature, and (in a password-gated
/// session) password proof. Says nothing about whether the identity key is
/// the one pinned for `peer_id`.
pub(crate) fn check_announcement(
    base_path: &str,
    peer_id: &str,
    ann: &PublicKeyAnnouncement,
    password_hash: Option<&str>,
) -> Result<()> {
    check_version(ann.v, "announcement")?;
    let fp = primitives::fingerprint_jwk(&ann.public_key);
    let input = wire::announce_input(
        base_path,
        peer_id,
        ann.timestamp,
        &fp,
        Some(ann.proof.as_deref().unwrap_or("")),
    );
    verify_signature(&ann.identity_key, &input, &ann.sig)?;
    check_proof(
        password_hash,
        &wire::announce_input(base_path, peer_id, ann.timestamp, &fp, None),
        ann.proof.as_deref(),
    )
}

fn keyex_signing_input(base_path: &str, msg: &KeyExchangeMessage) -> Vec<u8> {
    wire::keyex_input(
        base_path,
        &msg.from_id,
        &msg.to_id,
        msg.timestamp,
        &primitives::fingerprint_jwk(&msg.sender_public_key),
        &msg.iv,
        &msg.encrypted_key,
    )
}

/// Seal `group_key` for `to_id` and sign the result.
#[allow(clippy::too_many_arguments)]
pub(crate) fn seal(
    base_path: &str,
    from_id: &str,
    to_id: &str,
    identity: &Identity,
    ecdh: &ECDHKeyPair,
    peer_ecdh_public: &[u8],
    group_key: &[u8],
    timestamp: u64,
    password_hash: Option<&str>,
) -> Result<KeyExchangeMessage> {
    let shared = Zeroizing::new(primitives::derive_shared_key(
        &ecdh.private_key,
        peer_ecdh_public,
        None,
    )?);
    let key_json = Zeroizing::new(
        serde_json::to_string(&primitives::group_key_to_jwk(group_key)?)
            .map_err(|e| CryptoError::Serialization(e.to_string()))?,
    );
    let (ct, iv) = wire::encrypt_aad(
        &shared,
        key_json.as_bytes(),
        &wire::keyex_aad(base_path, from_id, to_id),
    )?;
    let mut msg = KeyExchangeMessage {
        v: WIRE_VERSION as u8,
        from_id: from_id.to_string(),
        to_id: to_id.to_string(),
        timestamp,
        sender_public_key: primitives::public_key_to_jwk(&ecdh.public_key)?,
        identity_key: identity.public_jwk.clone(),
        encrypted_key: B64.encode(ct),
        iv: B64.encode(iv),
        sig: String::new(),
        proof: None,
    };
    let input = keyex_signing_input(base_path, &msg);
    msg.sig = identity.sign(&input)?;
    msg.proof = password_hash.map(|hash| wire::password_proof(hash, &input));
    Ok(msg)
}

/// Check a key exchange message meant for `me`: version, addressee,
/// signature and (in a password-gated session) password proof. Says
/// nothing about whether the identity key is the one pinned for the sender.
pub(crate) fn check_keyex(
    base_path: &str,
    me: &str,
    msg: &KeyExchangeMessage,
    password_hash: Option<&str>,
) -> Result<()> {
    check_version(msg.v, "key exchange")?;
    if msg.from_id.is_empty() {
        return Err(CryptoError::InvalidKey(
            "key exchange message missing sender ID".into(),
        ));
    }
    if msg.from_id == me {
        return Err(CryptoError::VerificationFailed(
            "key exchange message from ourselves".into(),
        ));
    }
    if msg.to_id != me {
        return Err(CryptoError::VerificationFailed(format!(
            "key exchange message is for {}, not us",
            msg.to_id
        )));
    }
    let input = keyex_signing_input(base_path, msg);
    verify_signature(&msg.identity_key, &input, &msg.sig)?;
    check_proof(password_hash, &input, msg.proof.as_deref())
}

/// Open a checked key exchange message: the group key and its JWK.
pub(crate) fn open(
    base_path: &str,
    me: &str,
    msg: &KeyExchangeMessage,
    ecdh: &ECDHKeyPair,
) -> Result<(Zeroizing<Vec<u8>>, serde_json::Value)> {
    let sender = primitives::jwk_to_public_key(&msg.sender_public_key)?;
    let shared = Zeroizing::new(primitives::derive_shared_key(
        &ecdh.private_key,
        &sender,
        None,
    )?);
    let ct = B64
        .decode(&msg.encrypted_key)
        .map_err(|e| CryptoError::DecryptionFailed(format!("invalid base64: {e}")))?;
    let iv = B64
        .decode(&msg.iv)
        .map_err(|e| CryptoError::DecryptionFailed(format!("invalid base64: {e}")))?;
    let plain = Zeroizing::new(wire::decrypt_aad(
        &shared,
        &ct,
        &iv,
        &wire::keyex_aad(base_path, &msg.from_id, me),
    )?);
    let jwk: serde_json::Value = serde_json::from_slice(&plain)
        .map_err(|e| CryptoError::DecryptionFailed(format!("invalid JWK JSON: {e}")))?;
    let key = Zeroizing::new(primitives::jwk_to_group_key(&jwk)?);
    Ok((key, jwk))
}
