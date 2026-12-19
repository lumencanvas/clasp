import type { E2EConfig, E2EEnvelope, KeyStore } from './types'
import {
  generateGroupKey,
  generateECDHKeyPair,
  exportKey,
  importGroupKey,
  fingerprint,
  constantTimeEqual,
  toBase64,
  fromBase64,
} from './primitives'
import { WIRE_VERSION, envelopeAad, encryptAad, decryptAad } from './wire'
import {
  type Identity,
  type KeyExchangeMessage,
  asAnnouncement,
  asKeyExchange,
  announcement,
  checkAnnouncement,
  checkKeyExchange,
  loadOrCreateIdentity,
  open,
  seal,
} from './signed'

/** Subscription limits passed through to the client (see SubscribeOptions in @clasp-to/core). */
export interface SubscribeLimits {
  maxRate?: number
  epsilon?: number
}

/**
 * Minimal interface for the CLASP client operations E2ESession needs.
 * Matches the Clasp class from @clasp-to/core without importing it directly.
 */
export interface ClaspLike {
  set(address: string, value: unknown): void
  emit(address: string, payload?: unknown): void
  subscribe(
    pattern: string,
    callback: (data: unknown, address: string) => void,
    options?: SubscribeLimits
  ): () => void
  get connected(): boolean
}

/**
 * E2E encryption session for a single group/room/channel.
 * Manages signed key exchange, group key distribution, TOFU pinning of
 * peer identity keys, and encrypt/decrypt operations over CLASP paths.
 *
 * Trust rules (wire v2, the same as the Rust crate):
 * - Every announcement and key exchange message is signed by the sender's
 *   identity key; the identity key is pinned per peer on first use and a
 *   change goes through `onKeyChange`.
 * - The first group key is taken from any peer whose message verifies. A
 *   replacement (rotation) is taken only from a peer pinned before that
 *   message, and only if it is newer than the key held.
 * - In a password-gated session every announcement and key exchange
 *   message carries a proof of the password bound to that message.
 */
export class E2ESession {
  private client: ClaspLike
  private config: E2EConfig
  private store: KeyStore

  private groupKey: CryptoKey | null = null
  /** When the held group key was made (Unix ms). */
  private keyTimestamp = 0
  private identity: Identity | null = null
  private ecdhKeyPairPromise: Promise<{ publicKey: CryptoKey; privateKey: CryptoKey }> | null = null
  private peerPublicKeys = new Map<string, JsonWebKey>()
  private unsubscribes: (() => void)[] = []
  private started = false
  private destroyed = false
  private rotationTimer: ReturnType<typeof setInterval> | null = null
  private _lastRotation: number | null = null
  private _rotationCount = 0
  private seenNonces = new Set<string>()

  constructor(client: ClaspLike, config: E2EConfig) {
    this.client = client
    this.config = config
    this.store = config.store
  }

  /** Whether this session has an active group key. */
  get encrypted(): boolean {
    return this.groupKey !== null
  }

  /** Whether `destroy()` was called; the session cannot be used again. */
  get isDestroyed(): boolean {
    return this.destroyed
  }

  /** The base path used for E2E subpaths. */
  get basePath(): string {
    return this.config.basePath
  }

  /** Timestamp of the last key rotation (Unix ms), if any. */
  get lastRotation(): number | null {
    return this._lastRotation
  }

  /** Number of key rotations performed in this session. */
  get rotationCount(): number {
    return this._rotationCount
  }

  /** Fingerprint of this identity's signing key, for out-of-band checks. Null before start. */
  async identityFingerprint(): Promise<string | null> {
    return this.identity ? fingerprint(this.identity.publicJwk) : null
  }

  /**
   * Start the session: load or create the identity key, subscribe to key
   * exchange paths and attempt to load a persisted group key.
   */
  async start(): Promise<void> {
    if (this.destroyed) throw new Error('E2ESession has been destroyed')
    if (this.started) return
    this.started = true
    this.identity = await loadOrCreateIdentity(this.store, this.config.identityId)

    // Try loading persisted key
    const sessionId = this.sessionId()
    const stored = await this.store.loadGroupKey(sessionId)
    if (stored) {
      try {
        this.groupKey = await importGroupKey(stored.key)
        this.keyTimestamp = stored.storedAt
        // Restore rotation timestamp from persisted key
        this._lastRotation = stored.storedAt
      } catch {
        // Stored key is corrupted, delete it
        await this.store.deleteGroupKey(sessionId)
      }
    }

    // Subscribe to key exchange events
    this.subscribeKeyExchange()

    // Start automatic rotation timer if configured
    const interval = this.config.rotationInterval
    if (interval && interval > 0) {
      const effectiveInterval = Math.max(interval, 60_000) // minimum 60s
      this.rotationTimer = setInterval(async () => {
        if (this.destroyed || !this.groupKey) return
        try {
          await this.rotateKey()
          this.config.onRotation?.()
        } catch {
          // Non-fatal: rotation will retry on next interval
        }
      }, effectiveInterval)
    }
  }

  /**
   * Enable encryption: generate a new group key and start distributing it.
   * Publishes the signed public key so peers can request the key.
   */
  async enableEncryption(): Promise<void> {
    if (this.destroyed) throw new Error('E2ESession has been destroyed')
    if (!this.started) await this.start()

    const now = Date.now()
    await this.installGroupKey(await generateGroupKey(), now)
    this._lastRotation = now

    // Publish our ECDH public key to let peers know we're available
    await this.publishPublicKey()
  }

  /**
   * Request the group key from peers by publishing our signed public key.
   * Called when joining an encrypted group without a key.
   */
  async requestGroupKey(): Promise<void> {
    if (this.destroyed) throw new Error('E2ESession has been destroyed')
    if (!this.started) await this.start()
    if (this.groupKey) return
    await this.publishPublicKey()
  }

  /**
   * Encrypt a string value for `address` into an E2EEnvelope, bound to
   * the address and to this identity as sender.
   * Returns null if no group key is available.
   */
  async encrypt(address: string, value: string): Promise<E2EEnvelope | null> {
    if (this.destroyed) throw new Error('E2ESession has been destroyed')
    if (!this.groupKey) return null
    const from = this.config.identityId
    const plaintext = new TextEncoder().encode(value)
    const { ciphertext, iv } = await encryptAad(this.groupKey, plaintext, envelopeAad(address, from))
    return {
      _e2e: 1,
      v: WIRE_VERSION,
      from,
      ct: toBase64(ciphertext),
      iv: toBase64(iv),
    }
  }

  /**
   * Decrypt an E2EEnvelope received at `address` back to a string.
   * Returns null if decryption fails (wrong key, wrong address or sender,
   * tampering, no key, other version).
   */
  async decrypt(address: string, envelope: E2EEnvelope): Promise<string | null> {
    if (this.destroyed) throw new Error('E2ESession has been destroyed')
    if (envelope.v !== WIRE_VERSION || typeof envelope.from !== 'string') return null
    const key = this.groupKey ?? await this.tryLoadKey()
    if (!key) return null
    try {
      const ciphertext = fromBase64(envelope.ct)
      const iv = fromBase64(envelope.iv)
      const plaintext = await decryptAad(key, ciphertext, iv, envelopeAad(address, envelope.from))
      return new TextDecoder().decode(plaintext)
    } catch {
      return null
    }
  }

  /**
   * Rotate the group key: generate a new key and proactively distribute
   * to all cached peers. Use after removing a member.
   */
  async rotateKey(): Promise<void> {
    if (this.destroyed) throw new Error('E2ESession has been destroyed')
    if (!this.groupKey) return

    // A rotation in the same millisecond as the key it replaces would not
    // be newer to the peers that hold that key.
    const now = Math.max(Date.now(), this.keyTimestamp + 1)
    await this.installGroupKey(await generateGroupKey(), now)
    this._lastRotation = now
    this._rotationCount++

    // Re-publish our public key
    await this.publishPublicKey()

    // Proactively distribute to cached peers
    await this.distributeKeyToPeers()
  }

  /** Remove a peer's cached public key (e.g., after banning). */
  removePeer(peerId: string): void {
    this.peerPublicKeys.delete(peerId)
  }

  /** Clean up subscriptions and timers. */
  destroy(): void {
    this.destroyed = true
    if (this.rotationTimer !== null) {
      clearInterval(this.rotationTimer)
      this.rotationTimer = null
    }
    for (const unsub of this.unsubscribes) {
      unsub()
    }
    this.unsubscribes = []
    this.groupKey = null
    this.identity = null
    this.ecdhKeyPairPromise = null
    this.peerPublicKeys.clear()
    this.seenNonces.clear()
  }

  // --- Private ---

  private sessionId(): string {
    return this.config.basePath
  }

  private async installGroupKey(key: CryptoKey, timestamp: number): Promise<void> {
    this.groupKey = key
    this.keyTimestamp = timestamp
    await this.store.saveGroupKey(this.sessionId(), {
      key: await exportKey(key),
      storedAt: timestamp,
    })
  }

  private getECDHKeyPair(): Promise<{ publicKey: CryptoKey; privateKey: CryptoKey }> {
    if (!this.ecdhKeyPairPromise) {
      this.ecdhKeyPairPromise = generateECDHKeyPair()
    }
    return this.ecdhKeyPairPromise
  }

  private fresh(timestamp: number): boolean {
    const maxAge = this.config.maxAnnouncementAge
    if (maxAge === undefined || maxAge <= 0) return true
    const now = Date.now()
    return timestamp + maxAge >= now && timestamp <= now + 30_000
  }

  private async publishPublicKey(): Promise<void> {
    if (!this.client.connected || !this.identity) return
    const kp = await this.getECDHKeyPair()
    const ann = await announcement(
      this.config.basePath,
      this.config.identityId,
      this.identity,
      await exportKey(kp.publicKey),
      Date.now(),
      this.config.passwordHash
    )
    this.client.set(`${this.config.basePath}/_e2e/pubkey/${this.config.identityId}`, ann)
  }

  private async sealFor(peerId: string, peerEcdhPublic: JsonWebKey): Promise<KeyExchangeMessage> {
    return seal({
      basePath: this.config.basePath,
      fromId: this.config.identityId,
      toId: peerId,
      identity: this.identity!,
      ecdh: await this.getECDHKeyPair(),
      peerEcdhPublic,
      groupKey: this.groupKey!,
      timestamp: this.keyTimestamp,
      passwordHash: this.config.passwordHash,
    })
  }

  private subscribeKeyExchange(): void {
    const { basePath, identityId } = this.config

    // Watch for peer announcements
    const unsubPubkey = this.client.subscribe(
      `${basePath}/_e2e/pubkey/*`,
      async (data: unknown, address: string) => {
        try {
          if (!data || !this.client.connected || this.destroyed) return
          const peerId = address.split('/').pop()!
          if (peerId === identityId) return
          const ann = asAnnouncement(data)
          if (!ann || !this.fresh(ann.timestamp)) return
          if (!(await checkAnnouncement(basePath, peerId, ann, this.config.passwordHash))) return

          // TOFU on the identity key; throws if it changed and was not accepted
          await this.verifyPeerIdentity(peerId, ann.identityKey)
          if (this.destroyed) return
          this.peerPublicKeys.set(peerId, ann.publicKey)

          // Only distribute if we have the group key
          if (!this.groupKey) return
          const msg = await this.sealFor(peerId, ann.publicKey)
          if (this.destroyed) return
          this.client.emit(`${basePath}/_e2e/keyex/${peerId}`, msg)
        } catch {
          // TOFU rejection or key exchange failure: non-fatal
        }
      }
    )
    this.unsubscribes.push(unsubPubkey)

    // Watch for group keys sealed for us
    const unsubKeyex = this.client.subscribe(
      `${basePath}/_e2e/keyex/${identityId}`,
      async (data: unknown) => {
        try {
          if (!data || this.destroyed) return
          const msg = asKeyExchange(data)
          if (!msg) return
          if (!(await checkKeyExchange(basePath, identityId, msg, this.config.passwordHash))) return
          if (!this.fresh(msg.timestamp)) return
          const nonceKey = `${msg.fromId}:${msg.iv}`
          if (this.seenNonces.has(nonceKey)) return

          if (this.groupKey) {
            // Checked before pinning: a refused message pins nothing, so
            // a second one from the same sender is refused too.
            if (!(await this.isPinned(msg.fromId, msg.identityKey))) return
            if (msg.timestamp <= this.keyTimestamp) return
          }
          await this.verifyPeerIdentity(msg.fromId, msg.identityKey)
          const kp = await this.getECDHKeyPair()
          const key = await open(basePath, identityId, msg, kp.privateKey)
          if (this.destroyed) return
          // Re-check after the awaits: another message may have installed a newer key.
          if (this.groupKey && msg.timestamp <= this.keyTimestamp) return

          if (this.seenNonces.size >= 10_000) this.seenNonces.clear()
          this.seenNonces.add(nonceKey)
          this.peerPublicKeys.set(msg.fromId, msg.senderPublicKey)
          await this.installGroupKey(key, msg.timestamp)
          try {
            this.config.onGroupKey?.()
          } catch {
            // A throwing callback does not undo the key
          }
        } catch {
          // Failed to receive group key: non-fatal
        }
      }
    )
    this.unsubscribes.push(unsubKeyex)
  }

  private tofuId(peerId: string): string {
    return `${this.config.basePath}:${peerId}:identity`
  }

  /** Whether `identityJwk` is the key already pinned for `peerId`. */
  private async isPinned(peerId: string, identityJwk: JsonWebKey): Promise<boolean> {
    const stored = await this.store.loadTofuRecord(this.tofuId(peerId))
    return !!stored && constantTimeEqual(stored.fingerprint, await fingerprint(identityJwk))
  }

  /**
   * TOFU on the peer's identity key: pin it on first use. On a change,
   * `onKeyChange` must return true to accept; without it, changes throw.
   */
  private async verifyPeerIdentity(peerId: string, identityJwk: JsonWebKey): Promise<void> {
    const fp = await fingerprint(identityJwk)
    const recordId = this.tofuId(peerId)
    const stored = await this.store.loadTofuRecord(recordId)

    if (!stored) {
      await this.store.saveTofuRecord(recordId, {
        fingerprint: fp,
        firstSeen: Date.now(),
      })
      return
    }

    if (!constantTimeEqual(stored.fingerprint, fp)) {
      let accepted = false
      if (this.config.onKeyChange) {
        const result = this.config.onKeyChange(peerId, stored.fingerprint, fp)
        accepted = (result instanceof Promise ? await result : result) === true
      }
      if (!accepted) {
        throw new Error(`TOFU key change rejected for peer ${peerId}`)
      }
      // Update stored record to new fingerprint, preserving original firstSeen
      await this.store.saveTofuRecord(recordId, {
        fingerprint: fp,
        firstSeen: stored.firstSeen,
      })
    }
  }

  private async distributeKeyToPeers(): Promise<void> {
    if (!this.groupKey || !this.client.connected || !this.identity) return
    for (const [peerId, peerPubKeyJwk] of this.peerPublicKeys) {
      if (this.destroyed) break
      if (peerId === this.config.identityId) continue
      try {
        const msg = await this.sealFor(peerId, peerPubKeyJwk)
        this.client.emit(`${this.config.basePath}/_e2e/keyex/${peerId}`, msg)
      } catch {
        // Non-fatal: failed to distribute to one peer
      }
    }
  }

  private async tryLoadKey(): Promise<CryptoKey | null> {
    const stored = await this.store.loadGroupKey(this.sessionId())
    if (!stored) return null
    try {
      this.groupKey = await importGroupKey(stored.key)
      this.keyTimestamp = stored.storedAt
      return this.groupKey
    } catch {
      return null
    }
  }
}
