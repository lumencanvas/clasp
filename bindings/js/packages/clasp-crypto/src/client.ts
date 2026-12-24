import type { CryptoClientConfig, E2EConfig, E2EEnvelope } from './types'
import { E2ESession, type ClaspLike, type SubscribeLimits } from './protocol'

/** Check if a value is an E2E encrypted envelope. */
function isE2EEnvelope(value: unknown): value is E2EEnvelope {
  if (!value || typeof value !== 'object') return false
  const obj = value as Record<string, unknown>
  return obj._e2e === 1
    && typeof obj.ct === 'string'
    && typeof obj.iv === 'string'
    && typeof obj.v === 'number'
}

/**
 * CryptoClient wraps a Clasp instance to provide transparent E2E encryption.
 *
 * Usage:
 *   const crypto = new CryptoClient(clasp, { identityId, store })
 *   const session = crypto.session('/myapp/room/general')
 *   await session.start()
 *   await session.enableEncryption()
 *   crypto.emit('/myapp/room/general/messages', { text: 'hello' })
 *   crypto.subscribe('/myapp/room/general/messages', (data) => { ... })
 *
 * `set()` and `emit()` fail rather than send plaintext: an address under no
 * session, or under one that has no group key yet, is an error. `inner` is the
 * wrapped Clasp client, for what should not be encrypted.
 */
export class CryptoClient {
  /** Direct access to the underlying Clasp client for unencrypted operations. */
  readonly inner: ClaspLike

  private config: CryptoClientConfig
  private sessions = new Map<string, E2ESession>()

  constructor(client: ClaspLike, config: CryptoClientConfig) {
    this.inner = client
    this.config = config
  }

  /**
   * Get or create an E2ESession for a base path.
   * The session manages key exchange and encryption for one group/room/channel.
   */
  session(basePath: string, options?: Partial<E2EConfig>): E2ESession {
    let s = this.sessions.get(basePath)
    // A destroyed session cannot be started again.
    if (!s || s.isDestroyed) {
      s = new E2ESession(this.inner, {
        identityId: this.config.identityId,
        basePath,
        store: this.config.store,
        onKeyChange: this.config.onKeyChange,
        ...options,
      })
      this.sessions.set(basePath, s)
    }
    return s
  }

  /**
   * Set a value, encrypted with the group key of the session whose base path
   * covers `address`.
   *
   * Nothing is sent in plaintext unless asked for: this rejects when no
   * session covers the address (unless `allowPlaintext` is set) and when the
   * session has no group key yet. Use `inner` to send plaintext on purpose.
   */
  async set(address: string, value: unknown): Promise<void> {
    this.inner.set(address, await this.seal(address, value))
  }

  /**
   * Emit an event with its payload encrypted, under the same rules as
   * `set()`. An event without a payload has nothing to encrypt; the router
   * sees that it happened, as it does for any event.
   */
  async emit(address: string, payload?: unknown): Promise<void> {
    this.inner.emit(address, await this.seal(address, payload))
  }

  /**
   * Subscribe to a pattern with automatic decryption of E2E envelopes.
   * If the received value is an E2EEnvelope, it is decrypted before
   * calling the callback. Two kinds of value arrive as they are: a value that
   * is not an envelope (someone wrote plaintext, and nothing vouches for it),
   * and an envelope this client cannot decrypt.
   *
   * `options` go to the wrapped client's `subscribe()`.
   */
  subscribe(
    pattern: string,
    callback: (data: unknown, address: string) => void,
    options?: SubscribeLimits
  ): () => void {
    return this.inner.subscribe(pattern, async (data: unknown, address: string) => {
      try {
        if (isE2EEnvelope(data)) {
          const s = this.findSession(address)
          if (s) {
            const decrypted = await s.decrypt(address, data)
            if (decrypted !== null) {
              // Try parsing as JSON, fall back to string
              try {
                callback(JSON.parse(decrypted), address)
              } catch {
                callback(decrypted, address)
              }
              return
            }
          }
          // Couldn't decrypt: pass envelope as-is
          callback(data, address)
        } else {
          callback(data, address)
        }
      } catch {
        // Decryption failed: pass data as-is
        callback(data, address)
      }
    }, options)
  }

  /** Destroy all sessions. The wrapped client stays open. */
  close(): void {
    for (const s of this.sessions.values()) {
      s.destroy()
    }
    this.sessions.clear()
  }

  /**
   * The value to send for `address`: an envelope, or the value itself where
   * plaintext is allowed or there is nothing to encrypt.
   */
  private async seal(address: string, value: unknown): Promise<unknown> {
    const s = this.findSession(address)
    if (!s) {
      if (this.config.allowPlaintext) return value
      throw new Error(
        `Not sent: no encrypted session covers "${address}". Start one with session(basePath), ` +
        `or send plaintext on purpose with inner, or with allowPlaintext: true.`
      )
    }
    if (value === undefined) return value
    const text = typeof value === 'string' ? value : JSON.stringify(value)
    const envelope = s.encrypted ? await s.encrypt(address, text) : null
    if (!envelope) {
      throw new Error(
        `Not sent: the encrypted session "${s.basePath}" has no group key yet. ` +
        `Call enableEncryption(), or requestGroupKey() and wait for onGroupKey.`
      )
    }
    return envelope
  }

  /**
   * Find the session whose basePath is a prefix of the given address.
   * Uses longest-prefix match if multiple sessions could match.
   */
  private findSession(address: string): E2ESession | null {
    let best: E2ESession | null = null
    let bestLen = 0
    for (const [basePath, session] of this.sessions) {
      if ((address === basePath || address.startsWith(basePath + '/')) && basePath.length > bestLen) {
        best = session
        bestLen = basePath.length
      }
    }
    return best
  }
}
