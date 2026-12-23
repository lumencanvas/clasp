import type {
  Value,
  SubscriptionCallback,
  Unsubscribe,
  SignalDefinition,
  ErrorMessage,
  ParamValue,
  ConnectOptions,
  SubscribeOptions,
  TimelineKeyframe,
} from '@clasp-to/core'
import { QoS } from '@clasp-to/core'

/** Options for the clasp() entry point. */
export interface ClaspOptions {
  /** Device name shown to the router */
  name?: string
  /** Authentication token (cpsk_, cap_, or ent_ prefix) */
  token?: string
  /**
   * Refuse to send plaintext: every send outside an encrypted room fails.
   * It encrypts nothing by itself; join a room with `c.room()`.
   */
  encrypted?: boolean
  /** Auto-reconnect on disconnect (default: true) */
  reconnect?: boolean
  /** Auth server base URL override (default: inferred from router URL) */
  authUrl?: string
}

/** Options for creating an account on the relay's auth server. */
export interface RegisterOptions {
  /** 2 to 32 characters */
  username: string
  /** 6 characters or more */
  password: string
  /** A guest's `Device.id`, to keep it when the guest signs up. Needs `guestSecret`. */
  userId?: string
  /** The `Device.guestSecret` that came with `userId` */
  guestSecret?: string
}

/** Options for guest access. */
export interface GuestOptions {
  /** Display name; refused if a registered user has it */
  name?: string
  /** A guest id issued earlier, to be the same guest again. Needs `guestSecret`. */
  userId?: string
  /** The `Device.guestSecret` that came with `userId` */
  guestSecret?: string
}

/** Options for login. */
export interface LoginOptions {
  username: string
  password: string
}

/** Options for creating/joining an encrypted room. */
export interface RoomOptions {
  /**
   * Secret every member must know to get the key. Use a long random one: the
   * relay can try guesses against the proofs members publish.
   */
  password?: string
  /** Auto-rotate encryption keys on this interval (e.g. '1h', '5m') */
  rotateKeys?: string
  /** Callback when a peer's key changes (TOFU violation) */
  onKeyChange?: (peerId: string, oldFingerprint: string, newFingerprint: string) => boolean | Promise<boolean>
  /** Callback on key rotation events */
  onRotation?: () => void
  /** Refuse members' announcements older than this (ms). Off by default. */
  maxAnnouncementAge?: number
}

/** A rule for `buildRuleJSON()` and `c.rule()`, which build JSON for the relay's `--rules` file. */
export interface RuleDefinition {
  /** Human-readable name (defaults to id) */
  name?: string
  /** Whether the rule is active (default: true) */
  enabled?: boolean
  /** Address pattern that triggers on value change (on_change) or threshold check */
  when?: string
  /** Numeric threshold: fire when value rises above this */
  above?: number
  /** Numeric threshold: fire when value drops below this */
  below?: number
  /** Address pattern that triggers on event publish (on_event) */
  onEvent?: string
  /** @deprecated The relay's rules engine has no session triggers:
   *  buildRuleJSON throws. Trigger on an event your clients publish. */
  onSessionJoin?: string
  /** @deprecated As onSessionJoin. */
  onSessionLeave?: string
  /** Conditions that must be true for the rule to fire.
   *  Simple form: { '/path': value } checks equality.
   *  Operator form: { '/path': { gt: 10 } } uses comparison operators. */
  if?: Record<string, Value | { eq?: Value; ne?: Value; gt?: Value; gte?: Value; lt?: Value; lte?: Value }>
  /** Duration string for periodic trigger ('30s', '5m', '1h') */
  every?: string
  /** Actions to execute when the rule fires */
  then: RuleAction | RuleAction[]
  /** Minimum time between firings ('60s', '5m') */
  cooldown?: string
}

/** A single rule action. */
export interface RuleAction {
  /** Set a param: [address, value] */
  set?: [string, Value]
  /** Emit an event: [address, payload] */
  emit?: [string, Value]
  /** Copy trigger value to address: [address] */
  setFrom?: [string]
  /** Transform to apply with setFrom */
  transform?: RuleTransform
  /** Delay in milliseconds before next action */
  delay?: number
}

/** Rule transform for set_from_trigger actions. */
export type RuleTransform =
  | { type: 'identity' }
  | { type: 'scale'; factor: number; offset: number }
  | { type: 'clamp'; min: number; max: number }
  | { type: 'threshold'; value: number; above?: Value; below?: Value }
  | { type: 'invert'; min?: number; max?: number }
  // Deprecated: the relay's rules engine has no map, round or abs, and
  // buildRuleJSON throws for them. Kept so code naming them still compiles.
  | { type: 'map'; table: Record<string, Value> }
  | { type: 'round'; precision?: number }
  | { type: 'abs' }

/** Bridge protocol types (the protocols `clasp bridge` runs). */
export type BridgeProtocol =
  | 'osc'
  | 'midi'
  | 'mqtt'
  | 'artnet'
  | 'sacn'
  | 'dmx'
  | 'websocket'
  | 'http'
  | 'socketio'

/** Options for a `clasp bridge` command. */
export interface BridgeOptions {
  /** Port to listen on (OSC, Art-Net, WebSocket, HTTP); becomes `--addr 0.0.0.0:{port}` */
  port?: number
  /** The protocol side's address (`--addr`), when a port is not enough */
  addr?: string
  /** OSC, MIDI and Art-Net: where to send output of the same protocol (`--output`) */
  output?: string
  /** MQTT broker, `host:port` or `mqtt://host:port` */
  broker?: string
  /** MQTT topic filters to subscribe to */
  topics?: string[]
  /** Token for the router (passed as `CLASP_TOKEN`) */
  token?: string
  /** Serial port (DMX) */
  serial?: string
  /** Universe (Art-Net, DMX; for sACN the one universe received) */
  universe?: number
  /** Other protocol options, passed as `-o key=value` */
  extra?: Record<string, unknown>
  /** Docker image with the `clasp` CLI, for `toDockerCompose()` (default `clasp-cli`) */
  image?: string
  /** @deprecated Not supported by `clasp bridge`; ignored. Bridges use their protocol's namespace. */
  namespace?: string
  /** @deprecated Not supported by `clasp bridge`; ignored. */
  reconnect?: boolean
  /** @deprecated Not supported by `clasp bridge`; ignored. */
  subnet?: number
}

/** Discovered router info. */
export interface DiscoveredRouter {
  name: string
  url: string
}

/** Discovery watch event. */
export interface DiscoveryEvent {
  type: 'found' | 'lost' | 'error'
  name: string
  url?: string
  error?: Error
}

// --- Relay configuration types ---

/** App config for declarative scopes, write rules, visibility. */
export interface AppConfig {
  scopes?: string[]
  write_rules?: WriteRule[]
  snapshot_transforms?: SnapshotTransform[]
  snapshot_visibility?: SnapshotVisibility[]
  rate_limits?: RateLimits
}

/** Write validation rule. */
export interface WriteRule {
  path: string
  mode?: 'all' | 'any'
  allow_null_write?: boolean
  checks?: WriteCheck[]
  pre_checks?: WriteCheck[]
}

/** Individual write check (see the app config schema reference). */
export interface WriteCheck {
  type: 'state_field_equals_session' | 'state_not_null' | 'state_null'
    | 'value_field_equals_session' | 'segment_equals_session' | 'segment_not_state_field'
    | 'either_state_not_null' | 'require_value_field' | 'reject_unless_path_matches'
  field?: string
  /** State address to look up; `{address}` is the address being written. */
  lookup?: string
  /** For `either_state_not_null`. */
  lookup_a?: string
  lookup_b?: string
  segment?: string
  pattern?: string
  /** For `reject_unless_path_matches` (required there). */
  message?: string
  /** @deprecated The relay reads `lookup_a`; it never read this. */
  path_a?: string
  /** @deprecated The relay reads `lookup_b`; it never read this. */
  path_b?: string
  allow_if_missing?: boolean
  /** For `value_field_equals_session`: writing null passes. */
  allow_null?: boolean
}

/** Field redaction, applied to every delivery. */
export interface SnapshotTransform {
  path: string
  redact_fields?: string[]
}

/** Visibility rule, applied to every delivery. Give `path` or `path_contains`. */
export interface SnapshotVisibility {
  path?: string
  /** Matches any address containing this text; wins over `path`. */
  path_contains?: string
  visible: boolean | 'owner' | 'require_state_not_null'
  owner_segment?: string
  public_sub?: string
  lookup?: string
  /** The rule applies only while nothing is set at this address (needs `path`). */
  unless_set?: string
}

/** Rate limit config. */
export interface RateLimits {
  login_max_attempts?: number
  login_window_secs?: number
  register_max_attempts?: number
  register_window_secs?: number
}

/** Relay builder configuration. */
export interface RelayConfig {
  port?: number
  host?: string
  name?: string
  authPort?: number
  /** Turn off `/auth/guest` (`--no-guest`). */
  noGuest?: boolean
  /** Turn off `/auth/register` (`--no-register`). */
  noRegister?: boolean
  corsOrigin?: string | string[]
  adminTokenPath?: string
  tokenTtl?: number
  maxSessions?: number
  sessionTimeout?: number
  paramTtl?: number
  signalTtl?: number
  noTtl?: boolean
  verbose?: boolean
  logLevel?: 'error' | 'warn' | 'info' | 'debug' | 'trace'
  persist?: { path: string; interval?: number }
  journal?: { path: string } | 'memory'
  /** Admin API port (`--admin-port`): entity registry, journal queries, token revocation. Needs `authPort`. */
  adminPort?: number
  cert?: string
  key?: string
  /** Serve `wss://` with `cert` and `key` (`--ws-tls`; default true when both are set) */
  wsTls?: boolean
  appConfig?: AppConfig | string
  rules?: Record<string, unknown> | string
  trustAnchors?: string[]
  capMaxDepth?: number
  registryDb?: string
  /** `tls`: serve MQTT over TLS with the relay's certificate (`--mqtt-tls`). */
  mqtt?: { port: number; namespace?: string; allowPlaintext?: boolean; tls?: boolean }
  osc?: { port: number; namespace?: string; allowUnauthenticated?: boolean }
  quic?: { port: number; cert: string; key: string }
  federation?: { hub: string; id: string; namespaces: string[]; token?: string }
  rendezvous?: { port?: number; ttl?: number }
  drainTimeout?: number
  healthPort?: number
  healthHost?: string
}

/** Re-export core types for convenience. */
export type { Value, SubscriptionCallback, Unsubscribe, SignalDefinition, ErrorMessage, ParamValue, ConnectOptions, SubscribeOptions, TimelineKeyframe }
export { QoS }
