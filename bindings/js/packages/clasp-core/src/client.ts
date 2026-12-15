/**
 * CLASP Client Library for JavaScript/TypeScript
 *
 * Provides a high-level client for the CLASP (Creative Low-Latency Application Streaming Protocol).
 * Works in both Node.js and browser environments.
 *
 * @example Basic Usage
 * ```typescript
 * import { Clasp } from '@clasp-to/core';
 *
 * const client = new Clasp('ws://localhost:7330');
 * await client.connect();
 *
 * // Subscribe to changes
 * client.on('/lumen/layer/*\/opacity', (value, address) => {
 *   console.log(`${address} = ${value}`);
 * });
 *
 * // Set a value
 * client.set('/lumen/layer/0/opacity', 0.75);
 * ```
 *
 * @example Builder Pattern
 * ```typescript
 * const client = Clasp.builder('ws://localhost:7330')
 *   .withName('my-app')
 *   .withFeatures(['param', 'event', 'stream'])
 *   .build();
 *
 * await client.connect();
 * ```
 *
 * @module
 */

import { encode, decode, encodeMessage, RESUME_FROM_PRESENT } from './codec';
import {
  Message,
  Value,
  ConnectOptions,
  SubscriptionCallback,
  Unsubscribe,
  QoS,
  PROTOCOL_VERSION,
  WS_SUBPROTOCOL,
  SetMessage,
  SubscribeMessage,
  HelloMessage,
  WelcomeMessage,
  SnapshotMessage,
  PublishMessage,
  LoggedMessage,
  ParamValue,
  AckMessage,
  ErrorMessage,
  AnnounceMessage,
  SyncMessage,
  ResultMessage,
  BundleMessage,
  SignalDefinition,
} from './types';
import { ClaspBuilder } from './builder';
import { matchPattern } from './pattern';
import { keptCurrent } from './fresh';

/** ERROR codes that refuse the connection's token: Unauthorized, TokenExpired. */
const TOKEN_REFUSED = new Set([300, 302]);

/** The HELLO feature that asks the router for ERROR 201 on a GET miss. */
const NOT_FOUND_FEATURE = 'notfound';
/** The HELLO feature that asks the router for no ACK to a SET or BUNDLE
 * that succeeds; this client never reads them. */
const NO_ACK_FEATURE = 'noack';
/** ERROR code for an address with no value. */
const ADDRESS_NOT_FOUND = 201;

/**
 * CLASP client for real-time communication with CLASP routers.
 *
 * The Clasp class provides methods for:
 * - Connecting to CLASP servers via WebSocket
 * - Subscribing to address patterns with wildcard support
 * - Setting persistent parameter values
 * - Emitting one-shot events
 * - Streaming high-rate data
 * - Sending atomic bundles of messages
 *
 * @example
 * ```typescript
 * const clasp = new Clasp('ws://localhost:7330');
 * await clasp.connect();
 *
 * // Subscribe with wildcards
 * clasp.on('/sensor/*', (value, address) => {
 *   console.log(`${address}: ${value}`);
 * });
 *
 * // Set a parameter
 * clasp.set('/control/volume', 0.8);
 *
 * // Emit an event
 * clasp.emit('/cue/trigger', { cue: 'intro' });
 *
 * // Stream data
 * clasp.stream('/sensor/temperature', 23.5);
 * ```
 */
export class Clasp {
  private url: string;
  private options: ConnectOptions;
  private ws: WebSocket | null = null;
  private sessionId: string | null = null;
  private _connected = false;
  private params = new Map<string, Value>();
  /**
   * `cursor` is undefined for a plain subscription. For a resumable one it is
   * the highest log sequence delivered, or null while unknown.
   */
  private subscriptions = new Map<
    number,
    {
      pattern: string;
      callback: SubscriptionCallback;
      cursor?: number | null;
      since: number;
      limits?: { maxRate?: number; epsilon?: number };
    }
  >();
  /**
   * For each cached param, its revision and when it arrived, on the
   * `arrivals` count. A subscription's `since` is that count when it was
   * made, so it has been given every param that arrived after it.
   */
  private paramArrivals = new Map<string, { revision: number | undefined; order: number }>();
  private arrivals = 0;
  /** Highest LOGGED sequence given to plain subscriptions. */
  private loggedHigh = 0;
  private nextSubId = 1;
  private serverTimeOffset = 0;
  /** GETs waiting for the router, by address: a value, or undefined for none. */
  private pendingGets = new Map<string, (value: Value | undefined) => void>();
  private signals = new Map<string, SignalDefinition>();
  private lastError: ErrorMessage | null = null;
  private reconnectAttempts = 0;
  private maxReconnectAttempts = 10;
  private reconnectTimer: ReturnType<typeof setTimeout> | null = null;
  private intentionallyClosed = false;

  // Event callbacks
  private onConnectCallbacks: (() => void)[] = [];
  private onDisconnectCallbacks: ((reason?: string) => void)[] = [];
  private onErrorCallbacks: ((error: Error) => void)[] = [];
  private onReconnectCallbacks: ((attempt: number) => void)[] = [];

  constructor(url: string, options: ConnectOptions = {}) {
    this.url = url;
    this.options = {
      name: 'CLASP JS Client',
      features: ['param', 'event', 'stream'],
      reconnect: true,
      reconnectInterval: 5000,
      ...options,
    };
  }

  /**
   * Create a builder
   */
  static builder(url: string): ClaspBuilder {
    return new ClaspBuilder(url);
  }

  /**
   * Connect to server.
   *
   * @param timeout - Connection timeout in milliseconds (default: 10000 or options.connectionTimeout)
   * @throws Error if connection times out or fails
   */
  async connect(timeout?: number): Promise<void> {
    const effectiveTimeout = timeout ?? this.options.connectionTimeout ?? 10000;
    return new Promise((resolve, reject) => {
      let connectionTimeout: ReturnType<typeof setTimeout> | null = null;
      let resolved = false;
      // An ERROR refusing the token before WELCOME: retrying sends the same
      // token and gets the same answer, so this attempt is the last.
      let refusal: Error | null = null;

      const cleanup = () => {
        if (connectionTimeout) {
          clearTimeout(connectionTimeout);
          connectionTimeout = null;
        }
      };

      // Set up connection timeout
      connectionTimeout = setTimeout(() => {
        if (!resolved) {
          resolved = true;
          cleanup();
          this.ws?.close();
          this.ws = null;
          const error = new Error(`Connection timeout after ${effectiveTimeout}ms`);
          this.onErrorCallbacks.forEach((cb) => cb(error));
          reject(error);
        }
      }, effectiveTimeout);

      try {
        this.ws = new WebSocket(this.url, WS_SUBPROTOCOL);
        this.ws.binaryType = 'arraybuffer';

        this.ws.onopen = () => {
          this.sendHello();
        };

        this.ws.onmessage = (event) => {
          const data = new Uint8Array(event.data as ArrayBuffer);
          try {
            const message = decode(data);
            this.handleMessage(message);

            if (message.type === 'ERROR' && !resolved && TOKEN_REFUSED.has(message.code)) {
              refusal = new Error(`CLASP error ${message.code}: ${message.message}`);
            }

            if (message.type === 'WELCOME' && !resolved) {
              resolved = true;
              cleanup();
              this._connected = true;
              resolve();
              this.onConnectCallbacks.forEach((cb) => cb());
            }
          } catch (e) {
            console.warn('Decode error:', e);
          }
        };

        this.ws.onerror = (event) => {
          if (!resolved) {
            resolved = true;
            cleanup();
            const error = new Error('WebSocket error');
            this.onErrorCallbacks.forEach((cb) => cb(error));
            reject(error);
          }
        };

        this.ws.onclose = (event) => {
          this._connected = false;
          this.onDisconnectCallbacks.forEach((cb) => cb(event.reason));

          // Reject if not yet resolved (e.g., closed before WELCOME)
          if (!resolved) {
            resolved = true;
            cleanup();
            if (refusal) {
              const error = refusal;
              this.onErrorCallbacks.forEach((cb) => cb(error));
              reject(error);
              return;
            }
            reject(new Error(event.reason || 'Connection closed before WELCOME'));
          }

          // Reconnect if enabled and not intentionally closed
          if (this.options.reconnect && !this.intentionallyClosed) {
            this.scheduleReconnect();
          }
        };
      } catch (e) {
        resolved = true;
        cleanup();
        reject(e);
      }
    });
  }

  /**
   * Check if connected
   */
  get connected(): boolean {
    return this._connected;
  }

  /**
   * Get session ID
   */
  get session(): string | null {
    return this.sessionId;
  }

  /**
   * Get current server time (microseconds)
   */
  time(): number {
    return Date.now() * 1000 + this.serverTimeOffset;
  }

  /**
   * Subscribe to an address pattern.
   *
   * Patterns support wildcards:
   * - `*` matches exactly one path segment: `/a/*\/c` matches `/a/b/c`
   * - `**` matches any number of segments: `/a/**` matches `/a/b/c/d`
   *
   * @param pattern - Address pattern to subscribe to (supports wildcards)
   * @param callback - Function called when matching values are received
   * @param options - Optional subscription options
   * @param options.maxRate - Maximum updates per second (rate limiting)
   * @param options.epsilon - Minimum change threshold for numeric values
   * @returns Unsubscribe function - call to remove the subscription
   *
   * @example
   * ```typescript
   * // Subscribe to all faders
   * const unsub = clasp.subscribe('/mixer/fader/*', (value, address) => {
   *   console.log(`${address} = ${value}`);
   * }, { maxRate: 30 });
   *
   * // Later: unsubscribe
   * unsub();
   * ```
   */
  subscribe(pattern: string, callback: SubscriptionCallback, options?: { maxRate?: number; epsilon?: number }): Unsubscribe {
    const id = this.nextSubId++;

    const limits = options ? { maxRate: options.maxRate, epsilon: options.epsilon } : undefined;
    this.subscriptions.set(id, { pattern, callback, since: this.arrivals, limits });

    const msg: SubscribeMessage = { type: 'SUBSCRIBE', id, pattern, options: limits };

    this.send(msg);

    return () => {
      this.subscriptions.delete(id);
      this.send({ type: 'UNSUBSCRIBE', id });
    };
  }

  /**
   * Subscribe with a replay cursor, for at-least-once delivery of the events
   * the router logs (relays started with `--replay-pattern`).
   *
   * Events on logged addresses carry a log sequence. The client keeps the
   * highest one as this subscription's cursor, sends it when it resubscribes
   * after a reconnect, and drops any event at or below it, so the callback
   * sees each logged event once even across disconnects.
   *
   * @param options.after - Where to start: omit to start from now, `0` to
   *   replay everything the router still holds, or a cursor saved from an
   *   earlier run. If the router no longer holds events that old it sends
   *   ERROR 410 (see `getLastError()`) and replays what it has.
   * @returns The subscription: `cursor()` gives the position to save,
   *   `unsubscribe()` removes it.
   *
   * @example
   * ```typescript
   * const sub = clasp.subscribeResumable('/chat/**', (msg) => show(msg), {
   *   after: Number(localStorage.getItem('chat-cursor') ?? 0),
   * });
   * window.addEventListener('beforeunload', () => {
   *   localStorage.setItem('chat-cursor', String(sub.cursor() ?? 0));
   * });
   * ```
   */
  subscribeResumable(
    pattern: string,
    callback: SubscriptionCallback,
    options?: { after?: number },
  ): { id: number; cursor(): number | null; unsubscribe: Unsubscribe } {
    const id = this.nextSubId++;
    const cursor = options?.after ?? null;
    this.subscriptions.set(id, { pattern, callback, cursor, since: this.arrivals });
    this.send({
      type: 'SUBSCRIBE',
      id,
      pattern,
      options: { resume: cursor ?? RESUME_FROM_PRESENT },
    });
    return {
      id,
      cursor: () => this.subscriptions.get(id)?.cursor ?? null,
      unsubscribe: () => {
        this.subscriptions.delete(id);
        this.send({ type: 'UNSUBSCRIBE', id });
      },
    };
  }

  /**
   * Shorthand for subscribe
   */
  on(pattern: string, callback: SubscriptionCallback, options?: { maxRate?: number; epsilon?: number }): Unsubscribe {
    return this.subscribe(pattern, callback, options);
  }

  /**
   * Set a persistent parameter value.
   *
   * The value is stored on the server and broadcast to all subscribers.
   * Uses QoS.Confirm for reliable delivery.
   *
   * @param address - The parameter address (e.g., '/control/volume')
   * @param value - The value to set (number, string, boolean, array, or object)
   *
   * @example
   * ```typescript
   * clasp.set('/mixer/channel/1/volume', 0.75);
   * clasp.set('/scene/name', 'Main Stage');
   * clasp.set('/config/enabled', true);
   * ```
   */
  set(address: string, value: Value, options?: { ttl?: number; absolute?: boolean }): void {
    const msg: SetMessage = {
      type: 'SET',
      address,
      value,
      ttl: options?.ttl,
      absolute: options?.absolute,
    };
    this.send(msg, QoS.Confirm);
  }

  /**
   * Get current value (from the cache while a subscription keeps it current).
   *
   * An address with no value rejects at once with "No value at ..." on a
   * router that supports it (5.0 and later); an older router does not
   * answer, and the promise rejects with "Timeout" after 5 s. Use
   * {@link getOptional} to tell the two apart.
   */
  async get(address: string): Promise<Value> {
    const value = await this.getOptional(address);
    if (value === undefined) throw new Error(`No value at ${address}`);
    return value;
  }

  /**
   * Get current value (as {@link get}), or undefined if the router says
   * the address has no value (or none this client may see). Routers
   * older than 5.0 do not answer for such an address, so against them this
   * rejects with "Timeout" after 5 s instead.
   */
  async getOptional(address: string): Promise<Value | undefined> {
    // The cache only while a subscription keeps it current.
    if (this.params.has(address) && keptCurrent(this.subscriptions.values(), address)) {
      return this.params.get(address)!;
    }

    // Request from server
    return new Promise((resolve, reject) => {
      const timeout = setTimeout(() => {
        this.pendingGets.delete(address);
        reject(new Error('Timeout'));
      }, 5000);

      this.pendingGets.set(address, (value) => {
        clearTimeout(timeout);
        resolve(value);
      });

      this.send({ type: 'GET', address });
    });
  }

  /**
   * Emit a one-shot event.
   *
   * Events are not persisted on the server. They are delivered once
   * to all current subscribers and then forgotten.
   *
   * @param address - The event address
   * @param payload - Optional event payload data
   *
   * @example
   * ```typescript
   * // Trigger a cue
   * clasp.emit('/show/cue/trigger', { cue: 'intro', fadeTime: 2.0 });
   *
   * // Simple notification
   * clasp.emit('/alert/fire');
   * ```
   */
  emit(address: string, payload?: Value): void {
    const msg: PublishMessage = {
      type: 'PUBLISH',
      address,
      signal: 'event',
      payload: payload ?? null,
      timestamp: this.time(),
    };
    this.send(msg, QoS.Confirm);
  }

  /**
   * Send a high-rate stream sample.
   *
   * Stream messages use QoS.Fire (best effort, no confirmation) for
   * minimal latency. Use this for sensor data, audio levels, etc.
   * where occasional packet loss is acceptable.
   *
   * @param address - The stream address
   * @param value - The sample value
   *
   * @example
   * ```typescript
   * // Stream sensor data at high rate
   * setInterval(() => {
   *   clasp.stream('/sensor/accelerometer', {
   *     x: getAccelX(),
   *     y: getAccelY(),
   *     z: getAccelZ()
   *   });
   * }, 16); // ~60 Hz
   * ```
   */
  stream(address: string, value: Value): void {
    const msg: PublishMessage = {
      type: 'PUBLISH',
      address,
      signal: 'stream',
      value,
      timestamp: this.time(),
    };
    this.send(msg, QoS.Fire);
  }

  /**
   * Send gesture input (touch/pen/motion).
   *
   * Gesture messages track multi-touch or pen input through phases:
   * - 'start': Finger/pen touches the surface
   * - 'move': Finger/pen moves while touching
   * - 'end': Finger/pen lifts off
   * - 'cancel': Gesture was interrupted
   *
   * Uses QoS.Fire for minimal latency (suitable for high-frequency move events).
   *
   * @param address - The gesture address (e.g., '/input/touch/0')
   * @param gestureId - Unique identifier for this gesture stream
   * @param phase - Phase of the gesture ('start', 'move', 'end', 'cancel')
   * @param payload - Optional gesture data (e.g., position, pressure)
   *
   * @example
   * ```typescript
   * // Touch start
   * clasp.gesture('/input/touch/0', 1, 'start', { x: 100, y: 200 });
   *
   * // Touch move (high frequency)
   * clasp.gesture('/input/touch/0', 1, 'move', { x: 105, y: 210, pressure: 0.8 });
   *
   * // Touch end
   * clasp.gesture('/input/touch/0', 1, 'end', { x: 110, y: 220 });
   * ```
   */
  gesture(
    address: string,
    gestureId: number,
    phase: 'start' | 'move' | 'end' | 'cancel',
    payload?: Value
  ): void {
    const msg: PublishMessage = {
      type: 'PUBLISH',
      address,
      signal: 'gesture',
      phase,
      id: gestureId,
      payload: payload ?? null,
      timestamp: this.time(),
    };
    this.send(msg, QoS.Fire);
  }

  /**
   * Send timeline automation data.
   *
   * Timeline messages define keyframe animations that the router can interpolate.
   * Each keyframe specifies a time offset (in microseconds) and target value.
   *
   * @param address - The parameter address to animate
   * @param keyframes - Array of keyframes with time and value
   * @param options - Optional timeline options
   * @param options.loop - Whether the timeline should loop (default: false)
   * @param options.startTime - Start time in microseconds (defaults to current time)
   *
   * @example
   * ```typescript
   * // Fade opacity from 0 to 1 over 1 second
   * clasp.timeline('/lumen/layer/0/opacity', [
   *   { time: 0, value: 0.0 },
   *   { time: 1000000, value: 1.0 },  // 1 second = 1,000,000 microseconds
   * ]);
   *
   * // Looping animation
   * clasp.timeline('/effect/pulse', [
   *   { time: 0, value: 0.0 },
   *   { time: 500000, value: 1.0 },
   *   { time: 1000000, value: 0.0 },
   * ], { loop: true });
   *
   * // Scheduled start
   * clasp.timeline('/cue/fade', [
   *   { time: 0, value: 1.0 },
   *   { time: 2000000, value: 0.0 },
   * ], { startTime: clasp.time() + 5000000 });  // Start 5 seconds from now
   * ```
   */
  timeline(
    address: string,
    keyframes: Array<{ time: number; value: Value; easing?: 'linear' | 'ease-in' | 'ease-out' | 'ease-in-out' | 'step' }>,
    options?: { loop?: boolean; startTime?: number }
  ): void {
    const msg: PublishMessage = {
      type: 'PUBLISH',
      address,
      signal: 'timeline',
      keyframes,
      loop: options?.loop ?? false,
      timestamp: options?.startTime ?? this.time(),
    };
    this.send(msg, QoS.Confirm);
  }

  /**
   * Send an atomic bundle of messages.
   *
   * All messages in a bundle are delivered together, ensuring consistency.
   * Optionally schedule the bundle for execution at a specific server time.
   *
   * @param messages - Array of messages to bundle
   * @param options - Optional bundle options
   * @param options.at - Server timestamp (microseconds) for scheduled execution
   *
   * @example
   * ```typescript
   * // Atomic update of multiple values
   * clasp.bundle([
   *   { set: ['/light/1', 1.0] },
   *   { set: ['/light/2', 0.0] },
   *   { emit: ['/cue/complete', { cue: 'crossfade' }] }
   * ]);
   *
   * // Scheduled bundle (execute 100ms from now)
   * clasp.bundle([
   *   { set: ['/effect/strobe', true] }
   * ], { at: clasp.time() + 100000 });
   * ```
   */
  bundle(messages: Array<{ set?: [string, Value]; emit?: [string, Value] }>, options?: { at?: number }): void {
    const formatted: Message[] = messages.map((m) => {
      if (m.set) {
        return { type: 'SET' as const, address: m.set[0], value: m.set[1] };
      }
      if (m.emit) {
        return { type: 'PUBLISH' as const, address: m.emit[0], signal: 'event' as const, payload: m.emit[1] };
      }
      throw new Error('Invalid bundle message');
    });

    this.send(
      { type: 'BUNDLE', timestamp: options?.at, messages: formatted },
      QoS.Commit
    );
  }

  /**
   * The last value received for `address`; current only while a subscription matches it
   */
  cached(address: string): Value | undefined {
    return this.params.get(address);
  }

  /**
   * Get all announced signals.
   * Returns signals received via ANNOUNCE or RESULT messages.
   */
  getSignals(): SignalDefinition[] {
    return Array.from(this.signals.values());
  }

  /**
   * Query signals matching a pattern.
   *
   * @param pattern - Address pattern to match (supports wildcards)
   * @returns Array of matching signal definitions
   */
  querySignals(pattern: string): SignalDefinition[] {
    return Array.from(this.signals.values()).filter((signal) =>
      matchPattern(pattern, signal.address)
    );
  }

  /**
   * Get the last error received from the server.
   * Returns null if no error has been received.
   */
  getLastError(): ErrorMessage | null {
    return this.lastError;
  }

  /**
   * Clear the last error.
   */
  clearError(): void {
    this.lastError = null;
  }

  /**
   * Register connect callback
   */
  onConnect(callback: () => void): void {
    this.onConnectCallbacks.push(callback);
  }

  /**
   * Register disconnect callback
   */
  onDisconnect(callback: (reason?: string) => void): void {
    this.onDisconnectCallbacks.push(callback);
  }

  /**
   * Register error callback
   */
  onError(callback: (error: Error) => void): void {
    this.onErrorCallbacks.push(callback);
  }

  /**
   * Register reconnect callback.
   * Called when a reconnection attempt is made.
   *
   * @param callback - Function called with reconnect attempt number
   */
  onReconnect(callback: (attempt: number) => void): void {
    this.onReconnectCallbacks.push(callback);
  }

  /**
   * Close connection.
   * Disables auto-reconnect and closes the WebSocket.
   */
  close(): void {
    this.intentionallyClosed = true;
    if (this.reconnectTimer) {
      clearTimeout(this.reconnectTimer);
      this.reconnectTimer = null;
    }
    this.ws?.close();
    this.ws = null;
    this._connected = false;
  }

  // Private methods

  /**
   * Schedule a reconnection attempt with exponential backoff.
   */
  private scheduleReconnect(): void {
    if (this.reconnectAttempts >= this.maxReconnectAttempts) {
      const error = new Error(`Max reconnect attempts (${this.maxReconnectAttempts}) reached`);
      this.onErrorCallbacks.forEach((cb) => cb(error));
      return;
    }

    // Exponential backoff: base interval * 2^attempts, max 30 seconds
    const baseInterval = this.options.reconnectInterval || 5000;
    const delay = Math.min(baseInterval * Math.pow(1.5, this.reconnectAttempts), 30000);

    this.reconnectTimer = setTimeout(async () => {
      this.reconnectAttempts++;
      this.onReconnectCallbacks.forEach((cb) => cb(this.reconnectAttempts));

      try {
        await this.connect();
        // Reconnect successful - reset attempts and resubscribe
        this.reconnectAttempts = 0;
        await this.resubscribeAll();
      } catch (e) {
        // connect() will trigger onclose which will schedule another reconnect
      }
    }, delay);
  }

  /**
   * Resubscribe to all previously registered patterns after reconnect.
   */
  private async resubscribeAll(): Promise<void> {
    // Send subscribe messages for all existing subscriptions
    for (const [id, sub] of this.subscriptions) {
      const msg: SubscribeMessage = { type: 'SUBSCRIBE', id, pattern: sub.pattern, options: sub.limits };
      // A resumable subscription asks for what it missed while disconnected.
      if (sub.cursor !== undefined) {
        msg.options = { resume: sub.cursor ?? RESUME_FROM_PRESENT };
      }
      this.send(msg);
    }
  }

  private sendHello(): void {
    // `notfound` asks the router to answer a GET for an address with no value
    // instead of leaving it to time out; `noack` spares it an ACK per SET that
    // nothing here reads. A router that does not know a feature ignores it.
    const features = [...this.options.features!];
    for (const wanted of [NOT_FOUND_FEATURE, NO_ACK_FEATURE]) {
      if (!features.includes(wanted)) features.push(wanted);
    }
    const hello: HelloMessage = {
      type: 'HELLO',
      version: PROTOCOL_VERSION,
      name: this.options.name!,
      features,
      token: this.options.token,
    };
    this.send(hello);
  }

  private send(message: Message, qos: QoS = QoS.Fire): void {
    if (this.ws && this.ws.readyState === WebSocket.OPEN) {
      const frame = encodeMessage(message, { qos });
      this.ws.send(frame);
    }
  }

  private handleMessage(message: Message): void {
    switch (message.type) {
      case 'WELCOME': {
        const welcome = message as WelcomeMessage;
        this.sessionId = welcome.session;
        this.serverTimeOffset = welcome.time - Date.now() * 1000;
        break;
      }

      case 'SET': {
        const set = message as SetMessage;
        this.cacheParam(set.address, set.value, set.revision);
        this.notifySubscribers(set.address, set.value);
        break;
      }

      case 'SNAPSHOT': {
        const snapshot = message as SnapshotMessage;
        for (const param of snapshot.params) {
          // A snapshot repeats what the client may already hold: the one
          // after WELCOME and the one each SUBSCRIBE gets both hold values
          // older subscriptions were given. Those go only to subscriptions
          // made since the value arrived.
          const held = this.paramArrivals.get(param.address);
          const unchanged =
            held !== undefined &&
            held.revision === param.revision &&
            this.params.has(param.address) &&
            sameValue(this.params.get(param.address)!, param.value);
          // After the notifications below, every subscription has it.
          this.cacheParam(param.address, param.value, param.revision);

          // Resolve pending gets
          const resolver = this.pendingGets.get(param.address);
          if (resolver) {
            resolver(param.value);
            this.pendingGets.delete(param.address);
          }

          this.notifySubscribers(param.address, param.value, param, unchanged ? held.order : undefined);
        }
        break;
      }

      case 'PUBLISH': {
        const pub = message as PublishMessage;
        let value: Value;
        if (pub.signal === 'gesture') {
          // For gesture signals, merge phase/id into the value so subscribers
          // can access gesture metadata without needing raw message access
          const payload = (pub.payload ?? pub.value ?? {}) as { [key: string]: Value };
          value = {
            ...payload,
            ...(pub.phase !== undefined ? { phase: pub.phase } : {}),
            ...(pub.id !== undefined ? { gestureId: pub.id } : {}),
          };
        } else {
          value = pub.value ?? pub.payload ?? null;
        }
        this.notifySubscribers(pub.address, value);
        break;
      }

      case 'LOGGED': {
        const logged = message as LoggedMessage;
        const pub = logged.publish;
        const value = pub.value ?? pub.payload ?? null;
        const newToPlain = logged.seq > this.loggedHigh;
        for (const [, sub] of this.subscriptions) {
          if (!matchPattern(sub.pattern, pub.address)) continue;
          let deliver: boolean;
          if (sub.cursor === undefined) {
            deliver = newToPlain;
          } else {
            deliver = sub.cursor === null || logged.seq > sub.cursor;
            if (deliver) sub.cursor = logged.seq;
          }
          if (deliver) sub.callback(value, pub.address);
        }
        this.loggedHigh = Math.max(this.loggedHigh, logged.seq);
        break;
      }

      case 'PING':
        this.send({ type: 'PONG' });
        break;

      case 'PONG':
        // Response to our ping, nothing to do
        break;

      case 'ERROR': {
        const error = message as ErrorMessage;
        // A router that knows the `notfound` feature answers a GET for an
        // address with no value with ERROR 201. It is the reply to that GET,
        // not a failure, so it settles only that GET and is not logged.
        if (error.code === ADDRESS_NOT_FOUND && error.address !== undefined) {
          const resolver = this.pendingGets.get(error.address);
          if (resolver) {
            this.pendingGets.delete(error.address);
            resolver(undefined);
          }
          break;
        }
        console.error(`CLASP error ${error.code}: ${error.message}`, error.address ? `(address: ${error.address})` : '');
        this.lastError = error;
        break;
      }

      case 'ACK': {
        const ack = message as AckMessage;
        // The ACK that ends a resumable subscription's catch-up carries the
        // log position it has reached.
        if (ack.correlationId !== undefined && ack.revision !== undefined) {
          const sub = this.subscriptions.get(ack.correlationId);
          if (sub && sub.cursor !== undefined && ack.address === sub.pattern) {
            if (sub.cursor === null || ack.revision > sub.cursor) sub.cursor = ack.revision;
          }
        }
        // Acknowledgment received - could be extended to track pending requests
        // For now, just log at debug level
        if (typeof console.debug === 'function') {
          console.debug('CLASP ACK received:', ack.address, 'revision:', ack.revision);
        }
        break;
      }

      case 'ANNOUNCE': {
        const announce = message as AnnounceMessage;
        // Store announced signals
        for (const signal of announce.signals) {
          this.signals.set(signal.address, signal);
        }
        break;
      }

      case 'SYNC': {
        const sync = message as SyncMessage;
        // Process clock sync response
        if (sync.t2 !== undefined && sync.t3 !== undefined) {
          // Calculate round-trip time and update offset
          const t4 = Date.now() * 1000;
          const roundTrip = (t4 - sync.t1) - (sync.t3 - sync.t2);
          this.serverTimeOffset = sync.t2 - sync.t1 - roundTrip / 2;
        }
        break;
      }

      case 'RESULT': {
        const result = message as ResultMessage;
        // Store returned signals
        for (const signal of result.signals) {
          this.signals.set(signal.address, signal);
        }
        break;
      }

      case 'BUNDLE': {
        const bundle = message as BundleMessage;
        // Process all messages in the bundle
        for (const innerMsg of bundle.messages) {
          this.handleMessage(innerMsg);
        }
        break;
      }

      // Client-initiated messages not expected from server
      case 'HELLO':
      case 'SUBSCRIBE':
      case 'UNSUBSCRIBE':
      case 'GET':
      case 'QUERY':
        console.warn('Received unexpected client-type message:', message.type);
        break;
    }
  }

  private cacheParam(address: string, value: Value, revision: number | undefined): void {
    this.params.set(address, value);
    this.paramArrivals.set(address, { revision, order: ++this.arrivals });
  }

  /**
   * Call the callback of each subscription matching `address`. With
   * `arrivedAt`, the arrival order of a value the client already held, only
   * subscriptions made since then are called.
   */
  private notifySubscribers(address: string, value: Value, meta?: ParamValue, arrivedAt?: number): void {
    // A copy: a subscription made by a callback here gets the value from
    // its own snapshot, not also from this loop.
    for (const sub of [...this.subscriptions.values()]) {
      if (arrivedAt !== undefined && sub.since < arrivedAt) continue;
      if (!matchPattern(sub.pattern, address)) continue;
      // One callback that throws must not cost the others the value: its
      // arrival is already recorded, so a later snapshot would not repeat it.
      try {
        sub.callback(value, address, meta);
      } catch (e) {
        const error = e instanceof Error ? e : new Error(String(e));
        this.onErrorCallbacks.forEach((cb) => cb(error));
      }
    }
  }
}

/** Whether two values are the same, element by element for lists, maps and bytes. */
function sameValue(a: Value, b: Value): boolean {
  if (a === b) return true;
  if (typeof a === 'number' && typeof b === 'number') return Number.isNaN(a) && Number.isNaN(b);
  if (a === null || b === null || typeof a !== 'object' || typeof b !== 'object') return false;
  if (a instanceof Uint8Array || b instanceof Uint8Array) {
    return (
      a instanceof Uint8Array &&
      b instanceof Uint8Array &&
      a.length === b.length &&
      a.every((byte, i) => byte === b[i])
    );
  }
  if (Array.isArray(a) || Array.isArray(b)) {
    return (
      Array.isArray(a) &&
      Array.isArray(b) &&
      a.length === b.length &&
      a.every((item, i) => sameValue(item, b[i]))
    );
  }
  const keys = Object.keys(a);
  return (
    keys.length === Object.keys(b).length &&
    keys.every((key) => Object.prototype.hasOwnProperty.call(b, key) && sameValue(a[key], b[key]))
  );
}
