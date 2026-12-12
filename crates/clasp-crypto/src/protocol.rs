//! E2E encryption session — manages key exchange for one group/room/channel.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::{engine::general_purpose::STANDARD as B64, Engine};
use zeroize::{Zeroize, Zeroizing};

use crate::error::{CryptoError, Result};
use crate::primitives;
use crate::signed::{self, Identity};
use crate::storage::KeyStore;
use crate::types::{
    E2EEnvelope, ECDHKeyPair, KeyData, KeyExchangeMessage, PublicKeyAnnouncement, TofuRecord,
};
use crate::wire::{self, WIRE_VERSION};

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
    /// Shared secret of a password-gated session. It is never sent: peers
    /// prove they know it with an HMAC over each signed message.
    pub password_hash: Option<String>,
    /// Automatic key rotation interval. If set, `maybe_rotate()` will
    /// trigger rotation when this duration has elapsed since the last rotation.
    /// Minimum enforced: 60 seconds.
    pub rotation_interval: Option<Duration>,
    /// Called after automatic key rotation completes.
    pub on_rotation: Option<Arc<dyn Fn() + Send + Sync>>,
    /// Maximum age of a peer's announcement or key exchange message before
    /// rejection. `None` disables the check.
    pub max_announcement_age: Option<Duration>,
}

/// E2E encryption session state machine.
///
/// Manages signed key exchange, group key distribution, TOFU pinning of
/// peer identity keys, and encrypt/decrypt operations. This is the
/// protocol layer that works with messages; the CryptoClient (behind the
/// `client` feature) wires it to a CLASP client.
///
/// Trust rules (wire v2):
/// - Every announcement and key exchange message is signed by the
///   sender's identity key; the identity key is pinned per peer on first
///   use and a change goes through `on_key_change`.
/// - The first group key is taken from any peer whose message verifies.
///   A replacement (rotation) is taken only from a peer pinned before that
///   message, and only if it is newer than the key held.
/// - In a password-gated session every announcement and key exchange
///   message carries a proof of the password bound to that message.
pub struct E2ESession {
    config: E2ESessionConfig,
    group_key: Option<Vec<u8>>,
    /// When the held group key was made (Unix ms).
    key_timestamp: u64,
    identity: Option<Identity>,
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
            key_timestamp: 0,
            identity: None,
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

    /// Fingerprint of this identity's signing key, for out-of-band
    /// verification. `None` before `start`.
    pub fn identity_fingerprint(&self) -> Option<String> {
        self.identity
            .as_ref()
            .map(|id| primitives::fingerprint_jwk(&id.public_jwk))
    }

    /// Start the session: load or create the identity key and attempt to
    /// load a persisted group key.
    pub async fn start(&mut self) -> Result<()> {
        if self.destroyed {
            return Err(CryptoError::SessionDestroyed);
        }
        if self.started {
            return Ok(());
        }
        self.ensure_identity().await?;
        self.started = true;

        // Try loading persisted key (stored as JWK)
        let session_id = self.session_id();
        if let Some(data) = self.config.store.load_group_key(&session_id).await? {
            match primitives::jwk_to_group_key(&data.key) {
                Ok(key) => {
                    self.group_key = Some(key);
                    self.key_timestamp = data.stored_at;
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
        self.ensure_identity().await?;
        let creation_time = now_ms();
        self.install_group_key(primitives::generate_group_key(), creation_time)
            .await?;
        self.last_rotation = Some(creation_time);
        self.make_public_key_announcement()
    }

    /// Create a public key announcement (for requestGroupKey).
    pub async fn request_group_key(&mut self) -> Result<Option<PublicKeyAnnouncement>> {
        if self.destroyed {
            return Err(CryptoError::SessionDestroyed);
        }
        if self.group_key.is_some() {
            return Ok(None);
        }
        self.ensure_identity().await?;
        self.make_public_key_announcement().map(Some)
    }

    /// Encrypt a string value for `address` into an E2EEnvelope.
    pub fn encrypt(&self, address: &str, value: &str) -> Result<E2EEnvelope> {
        if self.destroyed {
            return Err(CryptoError::SessionDestroyed);
        }
        let key = self.group_key.as_ref().ok_or(CryptoError::NoGroupKey)?;
        let from = &self.config.identity_id;
        let (ciphertext, iv) =
            wire::encrypt_aad(key, value.as_bytes(), &wire::envelope_aad(address, from))?;
        Ok(E2EEnvelope {
            _e2e: 1,
            v: WIRE_VERSION as u8,
            from: from.clone(),
            ct: B64.encode(&ciphertext),
            iv: B64.encode(&iv),
        })
    }

    /// Decrypt an E2EEnvelope received at `address` back to a string.
    pub async fn decrypt(&mut self, address: &str, envelope: &E2EEnvelope) -> Result<String> {
        if self.destroyed {
            return Err(CryptoError::SessionDestroyed);
        }
        if envelope._e2e != 1 {
            return Err(CryptoError::DecryptionFailed("invalid E2E marker".into()));
        }
        if u32::from(envelope.v) != WIRE_VERSION {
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
                        self.key_timestamp = data.stored_at;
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
        let aad = wire::envelope_aad(address, &envelope.from);
        let plaintext = wire::decrypt_aad(&key, &ciphertext, &iv, &aad)?;
        String::from_utf8(plaintext)
            .map_err(|e| CryptoError::DecryptionFailed(format!("invalid UTF-8: {e}")))
    }

    /// Handle a peer's public key announcement, published at
    /// `{base}/_e2e/pubkey/{peer_id}`. Checks the signature, the password
    /// proof (password-gated sessions) and the pinned identity key.
    /// Returns a KeyExchangeMessage if we hold the group key.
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
        self.check_freshness(peer_id, "announcement", announcement.timestamp)?;
        signed::check_announcement(
            &self.config.base_path,
            peer_id,
            announcement,
            self.config.password_hash.as_deref(),
        )?;
        let peer_pub_bytes = primitives::jwk_to_public_key(&announcement.public_key)?;
        self.verify_peer_identity(peer_id, &announcement.identity_key)
            .await?;
        self.peer_public_keys
            .insert(peer_id.to_string(), peer_pub_bytes.clone());

        let group_key = match &self.group_key {
            Some(k) => Zeroizing::new(k.clone()),
            None => return Ok(None),
        };
        self.ensure_identity().await?;
        self.seal_for(peer_id, &peer_pub_bytes, &group_key)
            .map(Some)
    }

    /// Handle a key exchange message sent to us. Checks it, then takes the
    /// group key: the first one from any verified peer, a replacement only
    /// from a peer pinned before this message and only if it is newer.
    pub async fn handle_key_exchange(&mut self, msg: &KeyExchangeMessage) -> Result<()> {
        if self.destroyed {
            return Err(CryptoError::SessionDestroyed);
        }
        signed::check_keyex(
            &self.config.base_path,
            &self.config.identity_id,
            msg,
            self.config.password_hash.as_deref(),
        )?;
        self.check_freshness(&msg.from_id, "key exchange message", msg.timestamp)?;

        // Replay protection: reject messages with previously seen nonces
        let nonce_key = format!("{}:{}", msg.from_id, msg.iv);
        if self.seen_nonces.contains(&nonce_key) {
            return Err(CryptoError::Other(format!(
                "replayed key exchange message from {}",
                msg.from_id
            )));
        }

        if self.group_key.is_some() {
            // Checked before pinning: a refused message pins nothing, so a
            // second one from the same sender is refused too.
            if !self.is_pinned(&msg.from_id, &msg.identity_key).await? {
                return Err(CryptoError::VerificationFailed(format!(
                    "{} is not a known member and cannot replace the group key",
                    msg.from_id
                )));
            }
            if msg.timestamp <= self.key_timestamp {
                return Err(CryptoError::VerificationFailed(format!(
                    "group key from {} is not newer than the one held",
                    msg.from_id
                )));
            }
        }

        self.verify_peer_identity(&msg.from_id, &msg.identity_key)
            .await?;

        self.ensure_ecdh_key_pair();
        let (key, _jwk) = signed::open(
            &self.config.base_path,
            &self.config.identity_id,
            msg,
            self.ecdh_key_pair(),
        )?;
        if self.seen_nonces.len() >= 10_000 {
            self.seen_nonces.clear();
        }
        self.seen_nonces.insert(nonce_key);
        self.peer_public_keys.insert(
            msg.from_id.clone(),
            primitives::jwk_to_public_key(&msg.sender_public_key)?,
        );
        self.install_group_key(key.to_vec(), msg.timestamp).await
    }

    /// Rotate the group key. Returns KeyExchangeMessages for all cached peers.
    pub async fn rotate_key(&mut self) -> Result<Vec<(String, KeyExchangeMessage)>> {
        if self.destroyed {
            return Err(CryptoError::SessionDestroyed);
        }
        if self.group_key.is_none() {
            return Ok(vec![]);
        }
        self.ensure_identity().await?;

        // A rotation in the same millisecond as the key it replaces would
        // not be newer to the peers that hold that key.
        let rotation_time = now_ms().max(self.key_timestamp + 1);
        let new_key = Zeroizing::new(primitives::generate_group_key());
        self.install_group_key(new_key.to_vec(), rotation_time)
            .await?;
        self.last_rotation = Some(rotation_time);
        self.rotation_count += 1;

        let peers: Vec<(String, Vec<u8>)> = self
            .peer_public_keys
            .iter()
            .filter(|(id, _)| **id != self.config.identity_id)
            .map(|(id, pk)| (id.clone(), pk.clone()))
            .collect();
        let mut messages = Vec::with_capacity(peers.len());
        for (peer_id, peer_pub) in peers {
            if let Ok(msg) = self.seal_for(&peer_id, &peer_pub, &new_key) {
                messages.push((peer_id, msg));
            }
        }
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
        // ECDHKeyPair implements ZeroizeOnDrop and Identity holds its
        // private key in Zeroizing, so dropping clears them
        self.ecdh_key_pair = None;
        self.identity = None;
        self.peer_public_keys.clear();
        self.seen_nonces.clear();
    }

    // --- Private ---

    fn session_id(&self) -> String {
        self.config.base_path.clone()
    }

    async fn install_group_key(&mut self, key: Vec<u8>, timestamp: u64) -> Result<()> {
        let jwk = primitives::group_key_to_jwk(&key)?;
        if let Some(ref mut old) = self.group_key {
            old.zeroize();
        }
        self.group_key = Some(key);
        self.key_timestamp = timestamp;
        self.config
            .store
            .save_group_key(
                &self.session_id(),
                KeyData {
                    key: jwk,
                    stored_at: timestamp,
                },
            )
            .await
    }

    /// Load this identity's signing key, or create and persist one.
    async fn ensure_identity(&mut self) -> Result<()> {
        if self.identity.is_some() {
            return Ok(());
        }
        let id = &self.config.identity_id;
        let identity = match self.config.store.load_identity_key(id).await? {
            Some(data) => Identity::from_private(&wire::jwk_to_signing_key(&data.key)?)?,
            None => {
                let identity = Identity::generate()?;
                let jwk = wire::signing_key_to_jwk(&identity.private_key)?;
                self.config
                    .store
                    .save_identity_key(
                        id,
                        KeyData {
                            key: jwk,
                            stored_at: now_ms(),
                        },
                    )
                    .await?;
                identity
            }
        };
        self.identity = Some(identity);
        Ok(())
    }

    fn identity(&self) -> Result<&Identity> {
        self.identity
            .as_ref()
            .ok_or_else(|| CryptoError::Other("session not started".into()))
    }

    fn seal_for(
        &mut self,
        peer_id: &str,
        peer_pub: &[u8],
        group_key: &[u8],
    ) -> Result<KeyExchangeMessage> {
        self.ensure_ecdh_key_pair();
        signed::seal(
            &self.config.base_path,
            &self.config.identity_id,
            peer_id,
            self.identity()?,
            self.ecdh_key_pair(),
            peer_pub,
            group_key,
            self.key_timestamp,
            self.config.password_hash.as_deref(),
        )
    }

    fn check_freshness(&self, peer_id: &str, what: &str, ts: u64) -> Result<()> {
        let Some(max_age) = self.config.max_announcement_age else {
            return Ok(());
        };
        let now = now_ms();
        let max_age_ms = max_age.as_millis() as u64;
        let max_future_ms = DEFAULT_MAX_ANNOUNCEMENT_FUTURE.as_millis() as u64;
        if ts.saturating_add(max_age_ms) < now {
            return Err(CryptoError::Other(format!(
                "{what} from {peer_id} is too old ({} ms)",
                now.saturating_sub(ts)
            )));
        }
        if ts > now + max_future_ms {
            return Err(CryptoError::Other(format!(
                "{what} from {peer_id} is too far in the future ({} ms)",
                ts.saturating_sub(now)
            )));
        }
        Ok(())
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
        let ecdh = primitives::public_key_to_jwk(&self.ecdh_key_pair().public_key)?;
        signed::announcement(
            &self.config.base_path,
            &self.config.identity_id,
            self.identity()?,
            ecdh,
            now_ms(),
            self.config.password_hash.as_deref(),
        )
    }

    /// Whether `identity_jwk` is the key already pinned for `peer_id`.
    async fn is_pinned(&self, peer_id: &str, identity_jwk: &serde_json::Value) -> Result<bool> {
        let fp = primitives::fingerprint_jwk(identity_jwk);
        Ok(self
            .config
            .store
            .load_tofu_record(&self.tofu_id(peer_id))
            .await?
            .is_some_and(|r| primitives::constant_time_eq(r.fingerprint.as_bytes(), fp.as_bytes())))
    }

    fn tofu_id(&self, peer_id: &str) -> String {
        format!("{}:{}:identity", self.config.base_path, peer_id)
    }

    /// TOFU on the peer's identity key: pin it on first use. On a key
    /// change, calls `on_key_change`, which must return `true` to accept;
    /// without it, changes are rejected.
    async fn verify_peer_identity(
        &self,
        peer_id: &str,
        identity_jwk: &serde_json::Value,
    ) -> Result<()> {
        let fp = primitives::fingerprint_jwk(identity_jwk);
        let record_id = self.tofu_id(peer_id);

        match self.config.store.load_tofu_record(&record_id).await? {
            None => {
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
                Ok(())
            }
            Some(record) => {
                if !primitives::constant_time_eq(record.fingerprint.as_bytes(), fp.as_bytes()) {
                    let accepted = self
                        .config
                        .on_key_change
                        .as_ref()
                        .map(|cb| cb(peer_id, &record.fingerprint, &fp))
                        .unwrap_or(false);
                    if !accepted {
                        return Err(CryptoError::TofuViolation(peer_id.to_string()));
                    }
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
                Ok(())
            }
        }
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
