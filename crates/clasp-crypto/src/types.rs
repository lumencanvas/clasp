use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, ZeroizeOnDrop};

/// E2E encrypted envelope that flows through CLASP as a normal map value.
/// The ciphertext is bound to the address it is written to and to `from`
/// (AES-GCM additional data, see [`crate::wire::envelope_aad`]), so it does
/// not decrypt when moved to another address or attributed to another
/// sender. Members share the group key, so this binds `from` against
/// outsiders only; it is not a signature.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct E2EEnvelope {
    /// Marker field, always 1.
    pub _e2e: u8,
    /// Envelope version, [`crate::wire::WIRE_VERSION`].
    pub v: u8,
    /// Identity id of the sender.
    pub from: String,
    /// Base64-encoded ciphertext.
    pub ct: String,
    /// Base64-encoded IV (12 bytes for AES-GCM).
    pub iv: String,
}

/// Stored key material with metadata.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyData {
    /// The group key in JWK JSON format (interop with JS).
    pub key: serde_json::Value,
    /// When this key was stored (Unix ms).
    pub stored_at: u64,
}

/// Stored TOFU fingerprint record.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TofuRecord {
    /// Fingerprint of the peer's identity public key JWK.
    pub fingerprint: String,
    /// When this key was first seen (Unix ms).
    pub first_seen: u64,
}

/// ECDH key pair: public key (SEC1 encoded) + private key (scalar bytes).
/// Private key material is zeroed on drop. Not `Clone` to prevent
/// uncontrolled duplication of private key material.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct ECDHKeyPair {
    pub public_key: Vec<u8>,
    pub private_key: Vec<u8>,
}

/// ECDSA signing key pair.
/// Private key material is zeroed on drop. Not `Clone` to prevent
/// uncontrolled duplication of private key material.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct SigningKeyPair {
    pub public_key: Vec<u8>,
    pub private_key: Vec<u8>,
}

/// Key exchange message: the group key sealed for one peer, signed by the
/// sender's identity key (camelCase for JS interop).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyExchangeMessage {
    /// Wire version, [`crate::wire::WIRE_VERSION`].
    pub v: u8,
    pub from_id: String,
    /// The peer this message is for; a peer refuses one meant for another.
    pub to_id: String,
    /// When the sender made this key (Unix ms); a replacement must be newer.
    pub timestamp: u64,
    /// Sender's ECDH public key in JWK JSON format.
    pub sender_public_key: serde_json::Value,
    /// Sender's identity (ECDSA P-256) public key in JWK JSON format.
    pub identity_key: serde_json::Value,
    pub encrypted_key: String,
    pub iv: String,
    /// Base64 signature over [`crate::wire::keyex_input`].
    pub sig: String,
    /// Password proof over the same input, in password-gated sessions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proof: Option<String>,
}

/// Public key announcement, signed by the announcer's identity key
/// (camelCase for JS interop). The announcer's id is the last segment of
/// the address it is published at and is part of what is signed.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PublicKeyAnnouncement {
    /// Wire version, [`crate::wire::WIRE_VERSION`].
    pub v: u8,
    /// ECDH public key in JWK JSON format.
    pub public_key: serde_json::Value,
    /// Identity (ECDSA P-256) public key in JWK JSON format.
    pub identity_key: serde_json::Value,
    pub timestamp: u64,
    /// Password proof, in password-gated sessions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proof: Option<String>,
    /// Base64 signature over [`crate::wire::announce_input`].
    pub sig: String,
}
