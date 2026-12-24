/**
 * E2E encrypted envelope that flows through CLASP as a normal map value.
 * The ciphertext is bound to the address it is written to and to `from`
 * (AES-GCM additional data), so it does not decrypt when moved to another
 * address or attributed to another sender. Members share the group key, so
 * this binds `from` against outsiders only; it is not a signature.
 */
export interface E2EEnvelope {
  _e2e: 1
  /** Envelope version (2) */
  v: number
  /** Identity id of the sender */
  from: string
  /** Base64-encoded ciphertext */
  ct: string
  /** Base64-encoded IV (12 bytes for AES-GCM) */
  iv: string
}

/** Configuration for an E2ESession. */
export interface E2EConfig {
  /** Unique identity ID for this participant (e.g. user UUID) */
  identityId: string
  /** Base path for this encrypted group/room/channel */
  basePath: string
  /** Persistent key storage */
  store: KeyStore
  /** Called when a peer's identity key changes (TOFU violation).
   *  Must return true to accept the new key, or false to reject.
   *  If absent, key changes are rejected by default. */
  onKeyChange?: (peerId: string, oldFingerprint: string, newFingerprint: string) => boolean | Promise<boolean>
  /**
   * If set, the session is password-gated: peers get or give the group key
   * only with a proof of this secret, an HMAC bound to each signed message.
   * The secret itself is never sent.
   */
  passwordHash?: string
  /**
   * Automatic key rotation interval in milliseconds.
   * If set, the session will call `rotateKey()` on this interval.
   * Minimum enforced: 60000 ms (60 seconds).
   */
  rotationInterval?: number
  /** Called after automatic key rotation completes. */
  onRotation?: () => void
  /**
   * Called after a group key from a peer is installed: the first key, or
   * a rotation. Not called for keys this session makes itself.
   */
  onGroupKey?: () => void
  /**
   * Maximum age of a peer's announcement or key exchange message in
   * milliseconds; older ones are refused. Unset or 0 disables the check.
   */
  maxAnnouncementAge?: number
}

/** Configuration for the CryptoClient wrapper. */
export interface CryptoClientConfig {
  /** Unique identity ID for this participant */
  identityId: string
  /** Persistent key storage */
  store: KeyStore
  /** Called when a peer's public key changes (TOFU violation).
   *  Must return true to accept the new key, or false to reject. */
  onKeyChange?: (peerId: string, oldFingerprint: string, newFingerprint: string) => boolean | Promise<boolean>
  /**
   * Let `set()` and `emit()` send plaintext to addresses no session covers.
   * Off by default: they reject instead. A session without a group key
   * rejects either way.
   */
  allowPlaintext?: boolean
}

/** Stored key material in JWK format with metadata. */
export interface KeyData {
  /** The group/room key in JWK format */
  key: JsonWebKey
  /** When this key was stored */
  storedAt: number
}

/** Stored TOFU fingerprint record. */
export interface TofuRecord {
  /** Fingerprint of the peer's identity public key JWK */
  fingerprint: string
  /** When this key was first seen */
  firstSeen: number
}

/**
 * Pluggable persistence interface for crypto keys and TOFU records.
 * The identity signing key is kept with the group keys under the reserved
 * id `"\0identity:" + identityId`.
 */
export interface KeyStore {
  /** Save a group key for a session/group. */
  saveGroupKey(sessionId: string, data: KeyData): Promise<void>
  /** Load a group key for a session/group. */
  loadGroupKey(sessionId: string): Promise<KeyData | null>
  /** Delete a group key for a session/group. */
  deleteGroupKey(sessionId: string): Promise<void>
  /** Save a TOFU fingerprint record. */
  saveTofuRecord(id: string, record: TofuRecord): Promise<void>
  /** Load a TOFU fingerprint record. */
  loadTofuRecord(id: string): Promise<TofuRecord | null>
}

