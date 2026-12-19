import { Clasp, ClaspBuilder } from '@clasp-to/core'
import type { Value, SubscriptionCallback, Unsubscribe, SignalDefinition, ErrorMessage, SubscribeOptions, TimelineKeyframe } from '@clasp-to/core'
import { CryptoClient, MemoryKeyStore } from '@clasp-to/crypto'
import type { ClaspLike } from '@clasp-to/crypto'
import { Device } from './device'
import { Room } from './room'
import { BridgeCommand } from './bridge'
import { buildRuleJSON } from './rules'
import { parseDuration } from './duration'
import { authPost, authReply } from './auth'
import type {
  ClaspOptions,
  RegisterOptions,
  GuestOptions,
  LoginOptions,
  RoomOptions,
  RuleDefinition,
  BridgeProtocol,
  BridgeOptions,
} from './types'

/** Default auth port offset from WebSocket port. */
const AUTH_PORT_OFFSET = 20 // 7330 -> 7350

/**
 * Infer the auth server URL from the router WebSocket URL.
 * ws://host:7330 -> http://host:7350
 * wss://host:7330/path -> https://host:7350/path
 */
export function inferAuthUrl(wsUrl: string): string {
  const url = new URL(wsUrl)
  const wsPort = parseInt(url.port || '7330', 10)
  const authPort = wsPort + AUTH_PORT_OFFSET
  const protocol = url.protocol === 'wss:' ? 'https:' : 'http:'
  const path = url.pathname !== '/' ? url.pathname : ''
  return `${protocol}//${url.hostname}:${authPort}${path}`
}

/**
 * The main SDK client. Wraps Clasp, and CryptoClient once it has encrypted
 * rooms, to provide a human-friendly API.
 *
 * What is encrypted: the values and payloads sent to addresses under a room
 * made with `room()`. With `encrypted: true`, anything else refuses to send.
 */
export class EasyClient {
  private client: Clasp
  private crypto: CryptoClient | null = null
  /** `encrypted: true`: refuse to send anything in plaintext. */
  private encryptedOnly: boolean
  private url: string
  private authUrl: string
  private rooms = new Map<string, Room>()
  private roomPending = new Map<string, Promise<Room>>()

  constructor(client: Clasp, url: string, options: ClaspOptions = {}) {
    this.client = client
    this.url = url
    this.authUrl = options.authUrl || inferAuthUrl(url)
    this.encryptedOnly = options.encrypted === true
  }

  /** Direct access to the underlying Clasp client. It sends plaintext, also with `encrypted: true`. */
  get inner(): Clasp {
    return this.client
  }

  /**
   * Set a persistent parameter value. Encrypted when the address is under a
   * room; otherwise sent in plaintext, or refused with `encrypted: true`.
   */
  async set(address: string, value: Value): Promise<void> {
    if (this.inRoom(address)) return this.cryptoClient().set(address, value)
    this.requirePlaintext(address)
    this.client.set(address, value)
  }

  /**
   * Get current value (from cache or server). Rejects with "No value at ..."
   * for an address with no value (routers 5.0 and later), or "Timeout" from
   * older routers. A value set in a room comes back as its encrypted
   * envelope: read it with the room's `on()`.
   */
  async get(address: string): Promise<Value> {
    return this.client.get(address)
  }

  /**
   * Get current value, or undefined if the router says the address has no
   * value. Older routers do not answer for such an address, so against them
   * this rejects with "Timeout" after 5 s.
   */
  async getOptional(address: string): Promise<Value | undefined> {
    return this.client.getOptional(address)
  }

  /**
   * Subscribe to an address pattern, with optional limits (maxRate, epsilon).
   * Once this client has a room, or with `encrypted: true`, values from its
   * rooms are decrypted; plaintext from others arrives as it is.
   */
  on(pattern: string, callback: SubscriptionCallback, options?: SubscribeOptions): Unsubscribe {
    if (this.crypto || this.encryptedOnly) {
      return this.cryptoClient().subscribe(
        pattern,
        callback as (data: unknown, address: string) => void,
        options,
      )
    }
    return this.client.on(pattern, callback, options)
  }

  /**
   * Subscribe to an address pattern (alias for on()).
   * Provided for symmetry with the core Clasp API.
   */
  subscribe(pattern: string, callback: SubscriptionCallback, options?: SubscribeOptions): Unsubscribe {
    return this.on(pattern, callback, options)
  }

  /**
   * Emit a one-shot event. The payload is encrypted when the address is under
   * a room; otherwise sent in plaintext, or refused with `encrypted: true`.
   */
  async emit(address: string, payload?: Value): Promise<void> {
    if (this.inRoom(address)) return this.cryptoClient().emit(address, payload)
    this.requirePlaintext(address)
    this.client.emit(address, payload)
  }

  /** Send a high-rate stream sample. Never encrypted: throws for an address in a room, or with `encrypted: true`. */
  stream(address: string, value: Value): void {
    this.requirePlaintext(address, 'stream()')
    this.client.stream(address, value)
  }

  /**
   * Send gesture input. `gestureId` is an integer that ties the phases of one
   * touch together. Never encrypted: throws as `stream()` does.
   */
  gesture(
    address: string,
    gestureId: number,
    phase: 'start' | 'move' | 'end' | 'cancel',
    payload?: Value
  ): void {
    this.requirePlaintext(address, 'gesture()')
    this.client.gesture(address, gestureId, phase, payload)
  }

  /** Send timeline automation. Never encrypted: throws as `stream()` does. */
  timeline(
    address: string,
    keyframes: TimelineKeyframe[],
    options?: { loop?: boolean; startTime?: number }
  ): void {
    this.requirePlaintext(address, 'timeline()')
    this.client.timeline(address, keyframes, options)
  }

  /** Send an atomic bundle. Never encrypted: throws, sending nothing, as `stream()` does. */
  bundle(
    messages: Array<{ set?: [string, Value]; emit?: [string, Value] }>,
    options?: { at?: number }
  ): void {
    for (const m of messages) {
      const address = (m.set ?? m.emit)?.[0]
      if (address !== undefined) this.requirePlaintext(address, 'bundle()')
    }
    this.client.bundle(messages, options)
  }

  /** Get server time in microseconds. */
  time(): number {
    return this.client.time()
  }

  /** Check connection status. */
  get connected(): boolean {
    return this.client.connected
  }

  /** Get session ID. */
  get session(): string | null {
    return this.client.session
  }

  /** Get cached value without network request. */
  cached(address: string): Value | undefined {
    return this.client.cached(address)
  }

  /** Signals a client announced to the router. Not a list of the params that exist. */
  getSignals(): SignalDefinition[] {
    return this.client.getSignals()
  }

  /** Query announced signals matching a pattern. */
  querySignals(pattern: string): SignalDefinition[] {
    return this.client.querySignals(pattern)
  }

  /** Get the last error received from the server. */
  getLastError(): ErrorMessage | null {
    return this.client.getLastError()
  }

  /** Clear the last error. */
  clearError(): void {
    this.client.clearError()
  }

  // --- Device management ---

  /**
   * Create an account on the relay's auth server and get its token. The
   * relay needs a username (2 to 32 characters) and a password (6 or more),
   * and its app config decides the scopes: a client cannot ask for any.
   */
  async register(options: RegisterOptions): Promise<Device> {
    if (!options.username || !options.password) {
      throw new Error('register() needs a username and a password')
    }
    return this.authenticate('register', 'Registration', {
      username: options.username,
      password: options.password,
      user_id: options.userId,
      guest_secret: options.guestSecret,
    })
  }

  /** Login with existing credentials. */
  async login(options: LoginOptions): Promise<Device> {
    return this.authenticate('login', 'Login', {
      username: options.username,
      password: options.password,
    })
  }

  /** Get a guest token. Keep the device's `id` and `guestSecret` to be the same guest again. */
  async guest(options: GuestOptions = {}): Promise<Device> {
    return this.authenticate('guest', 'Guest access', {
      name: options.name,
      user_id: options.userId,
      guest_secret: options.guestSecret,
    })
  }

  private async authenticate(path: string, what: string, body: Record<string, unknown>): Promise<Device> {
    const { username, ...reply } = authReply(await authPost(`${this.authUrl}/auth/${path}`, what, body))
    return new Device({ ...reply, name: username, url: this.url, authUrl: this.authUrl })
  }

  // --- Encrypted rooms ---

  /**
   * Create or join an encrypted room: values and payloads sent to addresses
   * under `basePath` are encrypted with a key the members share. Addresses,
   * timing and sizes stay visible to the relay.
   *
   * Give a `password`. Without one, anyone who may write under `basePath`,
   * the relay's operator included, can join and get the key.
   *
   * Concurrent calls with the same basePath return the same Room.
   */
  async room(basePath: string, options: RoomOptions = {}): Promise<Room> {
    const existing = this.rooms.get(basePath)
    if (existing && !existing.destroyed) return existing

    // Prevent concurrent room creation for same basePath
    const pending = this.roomPending.get(basePath)
    if (pending) return pending

    const promise = this.createRoom(basePath, options)
    this.roomPending.set(basePath, promise)
    try {
      const room = await promise
      return room
    } finally {
      this.roomPending.delete(basePath)
    }
  }

  /**
   * Destroy a specific room by basePath.
   * Removes it from the client's room map and destroys its session.
   */
  destroyRoom(basePath: string): void {
    const room = this.rooms.get(basePath)
    if (room) {
      room.destroy()
      this.rooms.delete(basePath)
    }
  }

  private async createRoom(basePath: string, options: RoomOptions): Promise<Room> {
    const cryptoClient = this.cryptoClient()
    let rotationInterval: number | undefined
    if (options.rotateKeys) {
      rotationInterval = parseDuration(options.rotateKeys)
    }

    const session = cryptoClient.session(basePath, {
      passwordHash: options.password,
      rotationInterval,
      onKeyChange: options.onKeyChange,
      onRotation: options.onRotation,
      maxAnnouncementAge: options.maxAnnouncementAge,
    })
    await session.start()
    await session.enableEncryption()

    const r = new Room(basePath, cryptoClient, session)
    this.rooms.set(basePath, r)
    return r
  }

  /** The encryption wrapper, made on first use. Each connection is its own identity. */
  private cryptoClient(): CryptoClient {
    this.crypto ??= new CryptoClient(this.client as unknown as ClaspLike, {
      identityId: this.client.session || `sdk-${Date.now()}-${Math.random().toString(36).slice(2)}`,
      store: new MemoryKeyStore(),
    })
    return this.crypto
  }

  /** Whether a room of this client, or one being joined, covers `address`. */
  private inRoom(address: string): boolean {
    return [...this.rooms.keys(), ...this.roomPending.keys()].some(
      (base) => address === base || address.startsWith(base + '/')
    )
  }

  /** Throw unless `address` may be sent to in plaintext. `call` names a call that cannot encrypt. */
  private requirePlaintext(address: string, call?: string): void {
    if (call && this.inRoom(address)) {
      throw new Error(`Not sent: "${address}" is in an encrypted room and ${call} does not encrypt. Use the room's set() or emit().`)
    }
    if (this.encryptedOnly) {
      throw new Error(
        `Not sent: this client has encrypted: true, and "${address}" would go out in plaintext. ` +
        `Join a room first, const room = await c.room(basePath, { password }), and send with set() or emit() under its basePath.`
      )
    }
  }

  // --- Bridge helpers ---

  /**
   * Generate bridge CLI command/config for a protocol.
   * Does not spawn a process -- returns a BridgeCommand with .command, .toDockerCompose(), .toEnv().
   */
  bridge(protocol: BridgeProtocol, options: BridgeOptions = {}): BridgeCommand {
    return new BridgeCommand(protocol, this.url, options)
  }

  // --- Rules ---

  /**
   * Build a rule in the JSON format the relay reads. It only returns the
   * object: nothing is sent to the router, and the rule does not run until
   * you put it in the `rules` list of the file given to `--rules`.
   */
  rule(id: string, definition: RuleDefinition): Record<string, unknown> {
    return buildRuleJSON(id, definition)
  }

  // --- Lifecycle ---

  /** Register a callback for each connection after this one, so for a successful reconnect. */
  onConnect(callback: () => void): void {
    this.client.onConnect(callback)
  }

  /** Register disconnect callback. */
  onDisconnect(callback: (reason?: string) => void): void {
    this.client.onDisconnect(callback)
  }

  /** Register error callback. */
  onError(callback: (error: Error) => void): void {
    this.client.onError(callback)
  }

  /** Register a callback for each reconnect attempt, before it is known to succeed (see `onConnect`). */
  onReconnect(callback: (attempt: number) => void): void {
    this.client.onReconnect(callback)
  }

  /** Close the connection and clean up. Disables reconnect. */
  close(): void {
    for (const room of this.rooms.values()) {
      room.destroy()
    }
    this.rooms.clear()
    this.roomPending.clear()
    this.crypto?.close()
    this.client.close()
  }
}

/**
 * Connect to a CLASP router with minimal configuration.
 *
 * @example
 * ```typescript
 * import clasp from '@clasp-to/sdk'
 *
 * const c = await clasp('ws://localhost:7330')
 * const c = await clasp('ws://localhost:7330', { name: 'My App', token: 'cpsk_...' })
 *
 * // Refuse to send plaintext: everything goes through encrypted rooms
 * const c = await clasp('ws://localhost:7330', { encrypted: true })
 * const room = await c.room('/chat/private', { password: 'a long shared secret' })
 * ```
 */
export default async function clasp(url: string, options: ClaspOptions = {}): Promise<EasyClient> {
  const builder = new ClaspBuilder(url)
  if (options.name) builder.withName(options.name)
  if (options.token) builder.withToken(options.token)
  if (options.reconnect !== undefined) builder.withReconnect(options.reconnect)
  const client = await builder.connect()
  return new EasyClient(client, url, options)
}
