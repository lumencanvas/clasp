//! E2E encryption session — manages key exchange for one group/room/channel.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::{engine::general_purpose::STANDARD as B64, Engine};
use zeroize::{Zeroize, Zeroizing};

use crate::error::{CryptoError, Result};
use crate::primitives;
use crate::storage::KeyStore;
use crate::types::{
    E2EEnvelope, ECDHKeyPair, KeyData, KeyExchangeMessage, PublicKeyAnnouncement, TofuRecord,
};

/// Callback for TOFU key change events.
/// Must return `true` to accept the new key, or `false` to reject.
/// If absent, key changes are rejected by default.
pub type OnKeyChange = Arc<dyn Fn(&str, &str, &str) -> bool + Send + Sync>;

/// Minimum allowed rotation interval (60 seconds).
const MIN_ROTATION_INTERVAL: Duration = Duration::from_secs(60);

/// Default maximum future tolerance for key announcements (30 seconds).
const DEFAULT_MAX_ANNOUNCEMENT_FUTURE: Duration = Duration::from_secs(30);

/// Configuration for an E2E session.
pub struct E2ESessionConfig {
    pub identity_id: String,
    pub base_path: String,
    pub store: Arc<dyn KeyStore>,
    pub on_key_change: Option<OnKeyChange>,
    pub password_hash: Option<String>,
    /// Automatic key rotation interval. If set, `maybe_rotate()` will
    /// trigger rotation when this duration has elapsed since the last rotation.
    /// Minimum enforced: 60 seconds.
    pub rotation_interval: Option<Duration>,
    /// Called after automatic key rotation completes.
    pub on_rotation: Option<Arc<dyn Fn() + Send + Sync>>,
    /// Maximum age of a peer's public key announcement before rejection.
    /// Default: 5 minutes. Set to `None` to disable timestamp validation.
    pub max_announcement_age: Option<Duration>,
}

/// E2E encryption session state machine.
///
/// Manages ECDH key exchange, group key distribution, TOFU verification,
/// and encrypt/decrypt operations. This is the protocol layer that works
/// with raw bytes and messages — the CryptoClient (behind `client` feature)
/// wires it to a CLASP client.
pub struct E2ESession {
    config: E2ESessionConfig,
    group_key: Option<Vec<u8>>,
    ecdh_key_pair: Option<ECDHKeyPair>,
    peer_public_keys: HashMap<String, Vec<u8>>,
    started: bool,
    destroyed: bool,
    /// Timestamp of the last key rotation (Unix ms).
    last_rotation: Option<u64>,
    /// Number of key rotations performed in this session.
    rotation_count: u64,
    /// Set of seen nonces ("{from_id}:{iv}") for replay protection.
    seen_nonces: HashSet<String>,
}

impl E2ESession {
    pub fn new(config: E2ESessionConfig) -> Self {
        Self {
            config,
            group_key: None,
            ecdh_key_pair: None,
            peer_public_keys: HashMap::new(),
            started: false,
            destroyed: false,
            last_rotation: None,
            rotation_count: 0,
            seen_nonces: HashSet::new(),
        }
    }

    /// Whether this session has an active group key.
    pub fn encrypted(&self) -> bool {
        self.group_key.is_some()
    }

    /// The base path for this session's E2E subpaths.
    pub fn base_path(&self) -> &str {
        &self.config.base_path
    }

    /// Start the session: attempt to load a persisted group key.
    pub async fn start(&mut self) -> Result<()> {
        if self.destroyed {
            return Err(CryptoError::SessionDestroyed);
        }
        if self.started {
            return Ok(());
        }
        self.started = true;

        // Try loading persisted key (stored as JWK)
        let session_id = self.session_id();
        if let Some(data) = self.config.store.load_group_key(&session_id).await? {
            match primitives::jwk_to_group_key(&data.key) {
                Ok(key) => {
                    self.group_key = Some(key);
                    // Restore rotation timestamp from persisted key
                    self.last_rotation = Some(data.stored_at);
                }
                Err(_) => {
                    self.config.store.delete_group_key(&session_id).await?;
                }
            }
        }

        Ok(())
    }

    /// Enable encryption: generate a new group key.
    /// Returns a PublicKeyAnnouncement to be published via CLASP.
    pub async fn enable_encryption(&mut self) -> Result<PublicKeyAnnouncement> {
        if self.destroyed {
            return Err(CryptoError::SessionDestroyed);
        }

        let mut key = Zeroizing::new(primitives::generate_group_key());
        self.group_key = Some(key.to_vec());

        let creation_time = now_ms();
        self.last_rotation = Some(creation_time);

        // Persist as JWK for JS interop
        let jwk = primitives::group_key_to_jwk(&key)?;
        key.zeroize();
        self.config
            .store
            .save_group_key(
                &self.session_id(),
                KeyData {
                    key: jwk,
                    stored_at: creation_time,
                },
            )
            .await?;

        self.make_public_key_announcement()
    }

    /// Create a public key announcement (for requestGroupKey).
    pub fn request_group_key(&mut self) -> Result<Option<PublicKeyAnnouncement>> {
        if self.destroyed {
            return Err(CryptoError::SessionDestroyed);
        }
        if self.group_key.is_some() {
            return Ok(None);
        }
        self.make_public_key_announcement().map(Some)
    }

    /// Encrypt a string value into an E2EEnvelope.
    pub fn encrypt(&self, value: &str) -> Result<E2EEnvelope> {
        if self.destroyed {
            return Err(CryptoError::SessionDestroyed);
        }
        let key = self.group_key.as_ref().ok_or(CryptoError::NoGroupKey)?;
        let plaintext = value.as_bytes();
        let (ciphertext, iv) = primitives::encrypt(key, plaintext)?;
        Ok(E2EEnvelope {
            _e2e: 1,
            ct: B64.encode(&ciphertext),
            iv: B64.encode(&iv),
            v: 1,
        })
    }

    /// Decrypt an E2EEnvelope back to a string.
    pub async fn decrypt(&mut self, envelope: &E2EEnvelope) -> Result<String> {
        if self.destroyed {
            return Err(CryptoError::SessionDestroyed);
        }
        if envelope._e2e != 1 {
            return Err(CryptoError::DecryptionFailed("invalid E2E marker".into()));
        }
        if envelope.v != 1 {
            return Err(CryptoError::DecryptionFailed(
                "unsupported envelope version".into(),
            ));
        }
        let key = Zeroizing::new(match &self.group_key {
            Some(k) => k.clone(),
            None => {
                let session_id = self.session_id();
                match self.config.store.load_group_key(&session_id).await? {
                    Some(data) => {
                        let k = primitives::jwk_to_group_key(&data.key)?;
                        self.group_key = Some(k.clone());
                        k
                    }
                    None => return Err(CryptoError::NoGroupKey),
                }
            }
        });

        let ciphertext = B64
            .decode(&envelope.ct)
            .map_err(|e| CryptoError::DecryptionFailed(format!("invalid base64 ct: {e}")))?;
        let iv = B64
            .decode(&envelope.iv)
            .map_err(|e| CryptoError::DecryptionFailed(format!("invalid base64 iv: {e}")))?;
        let plaintext = primitives::decrypt(&key, &ciphertext, &iv)?;
        String::from_utf8(plaintext)
            .map_err(|e| CryptoError::DecryptionFailed(format!("invalid UTF-8: {e}")))
    }

    /// Handle a peer's public key announcement.
    /// Returns a KeyExchangeMessage if we have the group key and should distribute it.
    ///
    /// **Password-gated sessions**: If `password_hash` is set, the caller must
    /// verify the peer's password proof *before* calling this method. This method
    /// does not enforce password gating — it is the caller's responsibility.
    pub async fn handle_peer_pubkey(
        &mut self,
        peer_id: &str,
        announcement: &PublicKeyAnnouncement,
    ) -> Result<Option<KeyExchangeMessage>> {
        if self.destroyed {
            return Err(CryptoError::SessionDestroyed);
        }
        if peer_id == self.config.identity_id {
            return Ok(None);
        }

        // Timestamp validation: reject announcements that are too old or too far in the future
        if let Some(max_age) = self.config.max_announcement_age {
            let now = now_ms();
            let ts = announcement.timestamp;
            let max_age_ms = max_age.as_millis() as u64;
            let max_future_ms = DEFAULT_MAX_ANNOUNCEMENT_FUTURE.as_millis() as u64;
            if ts + max_age_ms < now {
                return Err(CryptoError::Other(format!(
                    "announcement from {peer_id} is too old ({} ms)",
                    now.saturating_sub(ts)
                )));
            }
            if ts > now + max_future_ms {
                return Err(CryptoError::Other(format!(
                    "announcement from {peer_id} is too far in the future ({} ms)",
                    ts.saturating_sub(now)
                )));
            }
        }

        // Convert JWK to SEC1 for internal crypto operations
        let peer_pub_bytes = primitives::jwk_to_public_key(&announcement.public_key)?;

        // TOFU verification (uses JWK fingerprint for JS interop)
        self.verify_peer_key(peer_id, &announcement.public_key)
            .await?;

        // Cache SEC1 bytes for crypto
        self.peer_public_keys
            .insert(peer_id.to_string(), peer_pub_bytes.clone());

        // Only distribute if we have the group key
        let group_key = Zeroizing::new(match &self.group_key {
            Some(k) => k.clone(),
            None => return Ok(None),
        });

        // Derive shared key and encrypt the group key as JWK JSON (JS interop)
        self.ensure_ecdh_key_pair();
        let kp = self.ecdh_key_pair();
        let shared = Zeroizing::new(primitives::derive_shared_key(
            &kp.private_key,
            &peer_pub_bytes,
            None,
        )?);
        let group_key_jwk = primitives::group_key_to_jwk(&group_key)?;
        let mut group_key_json = Zeroizing::new(
            serde_json::to_string(&group_key_jwk)
                .map_err(|e| CryptoError::Serialization(e.to_string()))?,
        );
        let (ct, iv) = primitives::encrypt(&shared, group_key_json.as_bytes())?;
        group_key_json.zeroize();

        let sender_pub_jwk = primitives::public_key_to_jwk(&kp.public_key)?;

        Ok(Some(KeyExchangeMessage {
            from_id: self.config.identity_id.clone(),
            encrypted_key: B64.encode(&ct),
            iv: B64.encode(&iv),
            sender_public_key: sender_pub_jwk,
        }))
    }

    /// Handle a key exchange message sent to us.
    /// Decrypts and stores the group key.
    pub async fn handle_key_exchange(&mut self, msg: &KeyExchangeMessage) -> Result<()> {
        if self.destroyed {
            return Err(CryptoError::SessionDestroyed);
        }
        // Reject empty sender ID — prevents TOFU bypass
        if msg.from_id.is_empty() {
            return Err(CryptoError::InvalidKey(
                "key exchange message missing sender ID".into(),
            ));
        }

        // Replay protection: reject messages with previously seen nonces
        let nonce_key = format!("{}:{}", msg.from_id, msg.iv);
        if !self.seen_nonces.insert(nonce_key) {
            return Err(CryptoError::Other(format!(
                "replayed key exchange message from {}",
                msg.from_id
            )));
        }
        // Cap nonce set size to prevent unbounded growth
        if self.seen_nonces.len() > 10_000 {
            self.seen_nonces.clear();
        }

        let sender_pub = primitives::jwk_to_public_key(&msg.sender_public_key)?;

        // TOFU verify sender (uses JWK fingerprint)
        self.verify_peer_key(&msg.from_id, &msg.sender_public_key)
            .await?;

        // Cache sender's public key for future key rotations
        self.peer_public_keys
            .insert(msg.from_id.clone(), sender_pub.clone());

        self.ensure_ecdh_key_pair();
        let kp = self.ecdh_key_pair();
        let shared = Zeroizing::new(primitives::derive_shared_key(
            &kp.private_key,
            &sender_pub,
            None,
        )?);

        let ct = B64
            .decode(&msg.encrypted_key)
            .map_err(|e| CryptoError::DecryptionFailed(format!("invalid base64: {e}")))?;
        let iv = B64
            .decode(&msg.iv)
            .map_err(|e| CryptoError::DecryptionFailed(format!("invalid base64: {e}")))?;

        let decrypted = primitives::decrypt(&shared, &ct, &iv)?;
        let mut key_json = Zeroizing::new(
            String::from_utf8(decrypted)
                .map_err(|e| CryptoError::DecryptionFailed(format!("invalid UTF-8: {e}")))?,
        );
        let key_jwk: serde_json::Value = serde_json::from_str(&key_json)
            .map_err(|e| CryptoError::DecryptionFailed(format!("invalid JWK JSON: {e}")))?;
        key_json.zeroize();
        let mut group_key = Zeroizing::new(primitives::jwk_to_group_key(&key_jwk)?);

        self.group_key = Some(group_key.to_vec());
        group_key.zeroize();

        // Persist as JWK
        self.config
            .store
            .save_group_key(
                &self.session_id(),
                KeyData {
                    key: key_jwk,
                    stored_at: now_ms(),
                },
            )
            .await?;

        Ok(())
    }

    /// Rotate the group key. Returns KeyExchangeMessages for all cached peers.
    pub async fn rotate_key(&mut self) -> Result<Vec<(String, KeyExchangeMessage)>> {
        if self.destroyed {
            return Err(CryptoError::SessionDestroyed);
        }
        if self.group_key.is_none() {
            return Ok(vec![]);
        }

        // Zeroize old key before replacing
        if let Some(ref mut old_key) = self.group_key {
            old_key.zeroize();
        }
        let mut new_key = Zeroizing::new(primitives::generate_group_key());
        self.group_key = Some(new_key.to_vec());

        let rotation_time = now_ms();
        self.last_rotation = Some(rotation_time);
        self.rotation_count += 1;

        let jwk = primitives::group_key_to_jwk(&new_key)?;
        let mut group_key_json = Zeroizing::new(
            serde_json::to_string(&jwk).map_err(|e| CryptoError::Serialization(e.to_string()))?,
        );
        new_key.zeroize();
        self.config
            .store
            .save_group_key(
                &self.session_id(),
                KeyData {
                    key: jwk,
                    stored_at: rotation_time,
                },
            )
            .await?;

        // Distribute to all cached peers
        self.ensure_ecdh_key_pair();
        let kp = self.ecdh_key_pair();
        let sender_pub_jwk = primitives::public_key_to_jwk(&kp.public_key)?;
        let mut messages = Vec::new();

        for (peer_id, peer_pub) in &self.peer_public_keys {
            if *peer_id == self.config.identity_id {
                continue;
            }
            if let Ok(shared) = primitives::derive_shared_key(&kp.private_key, peer_pub, None) {
                let mut shared = Zeroizing::new(shared);
                if let Ok((ct, iv)) = primitives::encrypt(&shared, group_key_json.as_bytes()) {
                    messages.push((
                        peer_id.clone(),
                        KeyExchangeMessage {
                            from_id: self.config.identity_id.clone(),
                            encrypted_key: B64.encode(&ct),
                            iv: B64.encode(&iv),
                            sender_public_key: sender_pub_jwk.clone(),
                        },
                    ));
                }
                shared.zeroize();
            }
        }
        group_key_json.zeroize();

        Ok(messages)
    }

    /// Remove a peer's cached public key.
    pub fn remove_peer(&mut self, peer_id: &str) {
        self.peer_public_keys.remove(peer_id);
    }

    /// Check whether automatic rotation is due.
    pub fn should_rotate(&self) -> bool {
        let interval = match self.config.rotation_interval {
            Some(d) => d.max(MIN_ROTATION_INTERVAL),
            None => return false,
        };
        if self.group_key.is_none() || self.destroyed {
            return false;
        }
        let last = self.last_rotation.unwrap_or(0);
        if last == 0 {
            return false;
        }
        let elapsed_ms = now_ms().saturating_sub(last);
        elapsed_ms >= interval.as_millis() as u64
    }

    /// Rotate the key if the rotation interval has elapsed.
    /// Returns any key exchange messages to distribute, plus a new
    /// `PublicKeyAnnouncement` so new peers can request the fresh key.
    pub async fn maybe_rotate(
        &mut self,
    ) -> Result<Option<(Vec<(String, KeyExchangeMessage)>, PublicKeyAnnouncement)>> {
        if !self.should_rotate() {
            return Ok(None);
        }
        let messages = self.rotate_key().await?;
        let announcement = self.make_public_key_announcement()?;
        if let Some(ref cb) = self.config.on_rotation {
            cb();
        }
        Ok(Some((messages, announcement)))
    }

    /// Number of key rotations performed in this session.
    pub fn rotation_count(&self) -> u64 {
        self.rotation_count
    }

    /// Timestamp of the last key rotation (Unix ms), if any.
    pub fn last_rotation(&self) -> Option<u64> {
        self.last_rotation
    }

    /// Destroy the session, zeroing all key material.
    pub fn destroy(&mut self) {
        self.destroyed = true;
        if let Some(ref mut key) = self.group_key {
            key.zeroize();
        }
        self.group_key = None;
        // ECDHKeyPair implements ZeroizeOnDrop, so dropping clears it
        self.ecdh_key_pair = None;
        self.peer_public_keys.clear();
        self.seen_nonces.clear();
    }

    // --- Private ---

    fn session_id(&self) -> String {
        self.config.base_path.clone()
    }

    /// Ensure the ECDH key pair is initialized. Call this before accessing
    /// `self.ecdh_key_pair` to avoid unnecessary cloning of private key material.
    fn ensure_ecdh_key_pair(&mut self) {
        if self.ecdh_key_pair.is_none() {
            self.ecdh_key_pair = Some(primitives::generate_ecdh_key_pair());
        }
    }

    /// Access the ECDH key pair (must call ensure_ecdh_key_pair first).
    fn ecdh_key_pair(&self) -> &ECDHKeyPair {
        self.ecdh_key_pair.as_ref().unwrap()
    }

    fn make_public_key_announcement(&mut self) -> Result<PublicKeyAnnouncement> {
        self.ensure_ecdh_key_pair();
        let kp = self.ecdh_key_pair();
        let jwk = primitives::public_key_to_jwk(&kp.public_key)?;
        Ok(PublicKeyAnnouncement {
            public_key: jwk,
            timestamp: now_ms(),
        })
    }

    /// TOFU verification using JWK fingerprint (matches JS implementation).
    /// Always stores the record on first use. On key change, calls the
    /// `on_key_change` callback which must return `true` to accept.
    /// If no callback is set, key changes are rejected.
    async fn verify_peer_key(
        &self,
        peer_id: &str,
        public_key_jwk: &serde_json::Value,
    ) -> Result<()> {
        let fp = primitives::fingerprint_jwk(public_key_jwk);
        let record_id = format!("{}:{}", self.config.base_path, peer_id);

        let stored = self.config.store.load_tofu_record(&record_id).await?;

        match stored {
            None => {
                // First time — trust on first use
                self.config
                    .store
                    .save_tofu_record(
                        &record_id,
                        TofuRecord {
                            fingerprint: fp,
                            first_seen: now_ms(),
                        },
                    )
                    .await?;
            }
            Some(record) => {
                if !primitives::constant_time_eq(record.fingerprint.as_bytes(), fp.as_bytes()) {
                    // Key changed — check if caller accepts
                    let accepted = self
                        .config
                        .on_key_change
                        .as_ref()
                        .map(|cb| cb(peer_id, &record.fingerprint, &fp))
                        .unwrap_or(false);
                    if !accepted {
                        return Err(CryptoError::TofuViolation(peer_id.to_string()));
                    }
                    // Update the stored record to the new fingerprint,
                    // preserving original first_seen
                    self.config
                        .store
                        .save_tofu_record(
                            &record_id,
                            TofuRecord {
                                fingerprint: fp,
                                first_seen: record.first_seen,
                            },
                        )
                        .await?;
                }
            }
        }

        Ok(())
    }
}

impl Drop for E2ESession {
    fn drop(&mut self) {
        if !self.destroyed {
            self.destroy();
        }
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[cfg(test)]
#[path = "protocol_tests.rs"]
mod tests;
