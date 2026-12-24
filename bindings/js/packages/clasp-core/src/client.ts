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
 * const client = await Clasp.builder('ws://localhost:7330')
 *   .withName('my-app')
 *   .withFeatures(['param', 'event', 'stream'])
 *   .connect();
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
  TimelineKeyframe,
  LoggedMessage,
  ParamValue,
  ServerInfo,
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
import { ADDRESS_NOT_FOUND, PendingGets } from './gets';
import { sameValue } from './same-value';
import { timelineValue, type Timeline } from './timeline';

/** ERROR codes that refuse the connection's token: Unauthorized, TokenExpired. */
const TOKEN_REFUSED = new Set([300, 302]);

/** The HELLO feature that asks the router for ERROR 201 on a GET miss. */
const NOT_FOUND_FEATURE = 'notfound';
/** The HELLO feature that asks the router for no ACK to a SET or BUNDLE
 * that succeeds; this client never reads them. */
const NO_ACK_FEATURE = 'noack';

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
type GesturePhase = 'start' | 'move' | 'end' | 'cancel';

export class Clasp {
  private url: string;
  private options: ConnectOptions;
  private ws: WebSocket | null = null;
  private sessionId: string | null = null;
  private serverInfo: ServerInfo | null = null;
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
  /** Ids for subscriptions and GETs, from one counter so an ERROR's correlation id names one request. */
  private nextId = 1;
  private serverTimeOffset = 0;
  /** GETs waiting for their reply. */
  private pendingGets = new PendingGets();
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
          this.scheduleReconnect();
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
            // Node's WebSocket fires no close event for a refused connection.
            if (!refusal) this.scheduleReconnect();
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
          this.scheduleReconnect();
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
   * What the router said about itself when the client last connected, or
   * null before. `features` lists `resume` when the router has an event log
   * (a resumable subscription gets what it missed) and `getid` when it
   * answers each GET with its own reply. A reconnect may reach a router of
   * another version.
   */
  get server(): ServerInfo | null {
    return this.serverInfo;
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
    const id = this.nextId++;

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
    const id = this.nextId++;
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
   *
   * @param address - The parameter address (e.g., '/control/volume')
   * @param value - The value to set (number, string, boolean, array, or object)
   * @param options - `ttl` in seconds (0: never expires) and `absolute`;
   *   `lock` holds the address so that only this client can write it, until
   *   `unlock` or it disconnects; `revision` writes only if the param is
   *   still at that revision. A refused write is logged and kept for
   *   `getLastError()`; `onError` is not called.
   *
   * @example
   * ```typescript
   * clasp.set('/mixer/channel/1/volume', 0.75);
   * clasp.set('/scene/name', 'Main Stage');
   * clasp.set('/config/enabled', true);
   * ```
   */
  set(
    address: string,
    value: Value,
    options?: { ttl?: number; absolute?: boolean; revision?: number; lock?: boolean; unlock?: boolean },
  ): void {
    const msg: SetMessage = {
      type: 'SET',
      address,
      value,
      ttl: options?.ttl,
      absolute: options?.absolute,
      revision: options?.revision,
      lock: options?.lock,
      unlock: options?.unlock,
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
   *
   * A 5.0 router answers each GET with its own reply, so the value is at
   * least as new as anything this client wrote before asking, and a GET it
   * refuses (no read scope) rejects at once. A GET still waiting when the
   * connection drops is asked again after the reconnect.
   */
  async getOptional(address: string): Promise<Value | undefined> {
    // The cache only while a subscription keeps it current.
    if (this.params.has(address) && keptCurrent(this.subscriptions.values(), address)) {
      return this.params.get(address)!;
    }

    const id = this.nextId++;
    return new Promise((resolve, reject) => {
      const timeout = setTimeout(() => {
        this.pendingGets.close(id);
        reject(new Error('Timeout'));
      }, 5000);
      const settled = <T>(end: (v: T) => void) => (v: T) => {
        clearTimeout(timeout);
        end(v);
      };
      this.pendingGets.open(id, { address, resolve: settled(resolve), reject: settled(reject) });
      this.send(this.pendingGets.request(id, address));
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
  ): void;
  /**
   * The gesture as one object, `{ id, phase, ...payload }`, as some 4.x apps
   * call it. The id and phase are taken out; the other fields are the payload.
   */
  gesture(address: string, gesture: { id: number; phase: GesturePhase; [field: string]: Value }): void;
  gesture(
    address: string,
    gestureId: number | { id: number; phase: GesturePhase; [field: string]: Value },
    phase?: GesturePhase,
    payload?: Value
  ): void {
    let id: number;
    if (typeof gestureId === 'object' && gestureId !== null) {
      const { id: inner, phase: innerPhase, ...rest } = gestureId;
      id = inner;
      phase = phase ?? innerPhase;
      payload = payload ?? (Object.keys(rest).length > 0 ? (rest as Value) : undefined);
    } else {
      id = gestureId;
    }
    const msg: PublishMessage = {
      type: 'PUBLISH',
      address,
      signal: 'gesture',
      phase,
      id,
      payload: payload ?? null,
      timestamp: this.time(),
    };
    this.send(msg, QoS.Fire);
  }

  /**
   * Send timeline automation: keyframes with times in microseconds from its
   * start. Subscribers get the timeline as a map value, which
   * `timelineFrom(value)` reads back; the router does not play it.
   *
   * @example
   * ```typescript
   * // Fade opacity from 0 to 1 over 1 second, starting in 5 seconds
   * clasp.timeline('/lumen/layer/0/opacity', [
   *   { time: 0, value: 0.0 },
   *   { time: 1_000_000, value: 1.0, easing: 'ease-out' },
   * ], { startTime: clasp.time() + 5_000_000 });
   *
   * // The same timeline as one object
   * clasp.timeline('/lumen/layer/0/opacity', { keyframes, startTime: clasp.time() + 5_000_000 });
   * ```
   */
  timeline(
    address: string,
    keyframes: TimelineKeyframe[],
    options?: { loop?: boolean; startTime?: number; duration?: number }
  ): void;
  timeline(address: string, timeline: Partial<Timeline>): void;
  timeline(
    address: string,
    keyframes: TimelineKeyframe[] | Partial<Timeline>,
    options?: { loop?: boolean; startTime?: number; duration?: number }
  ): void {
    const given: Partial<Timeline> = Array.isArray(keyframes) ? { ...options, keyframes } : { ...keyframes };
    const timeline: Timeline = {
      ...given,
      keyframes: Array.isArray(given.keyframes) ? given.keyframes : [],
      loop: given.loop ?? false,
    };
    const msg: PublishMessage = {
      type: 'PUBLISH',
      address,
      signal: 'timeline',
      value: timelineValue(timeline),
      timestamp: timeline.startTime ?? this.time(),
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

  /** The same as `close()`. */
  disconnect(): void {
    this.close();
  }

  // Private methods

  /**
   * Schedule a reconnection attempt with exponential backoff, if
   * reconnecting is on and none is scheduled yet (a failed connection can
   * report both an error and a close).
   */
  private scheduleReconnect(): void {
    if (this.intentionallyClosed || !this.options.reconnect || this.reconnectTimer) return;

    if (this.reconnectAttempts >= this.maxReconnectAttempts) {
      const error = new Error(`Max reconnect attempts (${this.maxReconnectAttempts}) reached`);
      this.onErrorCallbacks.forEach((cb) => cb(error));
      return;
    }

    // Exponential backoff: base interval * 1.5^attempts, max 30 seconds
    const baseInterval = this.options.reconnectInterval || 5000;
    const delay = Math.min(baseInterval * Math.pow(1.5, this.reconnectAttempts), 30000);

    this.reconnectTimer = setTimeout(async () => {
      this.reconnectTimer = null;
      this.reconnectAttempts++;
      this.onReconnectCallbacks.forEach((cb) => cb(this.reconnectAttempts));

      try {
        await this.connect();
        // Reconnect successful - reset attempts and resubscribe
        this.reconnectAttempts = 0;
        await this.resubscribeAll();
        // Their replies were lost with the old connection.
        for (const get of this.pendingGets.requests()) this.send(get);
      } catch (e) {
        // connect() has scheduled the next attempt, unless the token was refused.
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
        this.serverInfo = { name: welcome.name, version: welcome.version, features: welcome.features };
        this.serverTimeOffset = welcome.time - Date.now() * 1000;
        this.pendingGets.welcome(welcome.features);
        // Values the client held before a reconnect go to its callbacks once
        // more, from the first snapshot that holds them, as in 4.3: an app
        // may have cleared what it showed when the connection dropped.
        // Later snapshots on this connection repeat them only to newer
        // subscriptions.
        this.paramArrivals.clear();
        break;
      }

      case 'SET': {
        const set = message as SetMessage;
        this.cacheParam(set.address, set.value, set.revision);
        // The revision as `meta`, as for a snapshot's values.
        const { address, value, revision } = set;
        this.notifySubscribers(address, value, revision === undefined ? undefined : { address, value, revision });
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

          this.notifySubscribers(param.address, param.value, param, unchanged ? held.order : undefined);
        }
        this.pendingGets.snapshot(snapshot);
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
        // not a failure, so it settles only that GET and is not logged. A
        // refused GET fails at once, on a router that echoes GET ids.
        this.pendingGets.error(error);
        if (error.code === ADDRESS_NOT_FOUND) break;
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

