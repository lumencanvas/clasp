import type { Shape } from './shape'
import type { PointConfig } from './points'
import type { Browsed } from './browse'
// Protocol types
/** The industrial gateways' protocols, from clasp-industrial. */
export type IndustrialProtocol = 'modbus' | 'modbus-rtu' | 'opcua' | 's7' | 'melsec' | 'fins' | 'knx' | 'iec104' | 'iec61850' | 'iec61850-goose' | 'can' | 'j1939' | 'canopen' | 'mbus' | 'logix' | 'ads' | 'bacnet' | 'sparkplug'
  | 'zigbee2mqtt' | 'zwave-js-ui' | 'chirpstack' | 'ttn' | 'mtconnect' | 'opcua-pubsub'
export type Protocol = 'osc' | 'midi' | 'artnet' | 'sacn' | 'dmx' | 'mqtt' | 'websocket' | 'socketio' | 'http' | IndustrialProtocol
export type RouterProtocol = 'clasp'
export type AnyProtocol = Protocol | RouterProtocol

export type ConnectionStatus = 'connected' | 'running' | 'starting' | 'reconnecting' | 'error' | 'disconnected' | 'available' | 'stopped'

export interface Router {
  id: string
  type: 'clasp'
  protocol: 'clasp'
  name: string
  address: string
  status: ConnectionStatus
  error?: string
  announce?: boolean
  isRemote?: boolean
  remoteAddress?: string
  discoveredFrom?: string

  // Core
  maxSessions?: number
  sessionTimeout?: number

  // Auth (CPSK)
  authEnabled?: boolean
  token?: string
  tokenFileContent?: string
  authPort?: number
  authDb?: string
  adminTokenPath?: string
  tokenTtl?: number
  corsOrigin?: string

  // Transports
  quicEnabled?: boolean
  quicPort?: number
  certPath?: string
  keyPath?: string
  mqttBridgeEnabled?: boolean
  mqttBridgePort?: number
  mqttBridgeNamespace?: string
  oscBridgeEnabled?: boolean
  oscBridgePort?: number
  oscBridgeNamespace?: string

  // TTL
  paramTtl?: number
  signalTtl?: number
  noTtl?: boolean

  // Persistence
  persistEnabled?: boolean
  persistPath?: string
  persistInterval?: number
  journalEnabled?: boolean
  journalPath?: string
  journalMemory?: boolean

  // Federation
  federationEnabled?: boolean
  federationHub?: string
  federationId?: string
  federationToken?: string

  // Operations
  healthEnabled?: boolean
  healthPort?: number
  metricsEnabled?: boolean
  metricsPort?: number
  drainTimeout?: number
  rendezvousPort?: number
  rendezvousTtl?: number

  // Rules
  rulesPath?: string
  /** Run the rules written on the Rules page; rulesContent is filled at start. */
  useRules?: boolean
  rulesContent?: string

  // Access (the relay's app config), from the Access page
  useAppConfig?: boolean
  appConfigContent?: string
  allowSignups?: boolean
  allowGuests?: boolean

  // Limits: operations a second per client, 0 for none
  rateLimit?: number

  // Memory
  journalBackend?: 'sqlite' | 'defra'
  defraUrl?: string

  // Doors
  mqttAnonymous?: boolean

  // The CLASP Console, on 127.0.0.1
  consoleEnabled?: boolean
  consolePort?: number
}

/** A snapshot of the setup kept in DefraDB (electron/ipc/defra.js). */
export interface DefraSnapshot {
  patchId: string
  name: string
  note: string
  /** The patch file, as JSON: no passwords or codes. */
  patch: string
  /** The rules, as the Rules page keeps them, as JSON. */
  rules: string
  /** The access settings, as the relay's app config, as JSON. */
  access: string
  owner: string
  createdAt: number
}

export type DefraSnapshotInfo = Pick<DefraSnapshot, 'patchId' | 'name' | 'note' | 'owner' | 'createdAt'> & { _docID: string }

/** Settings of the app itself, kept by the main process. */
export interface AppSettings {
  /** Closing the window hides it; devices and cables keep running. */
  keepRunning: boolean
  openAtLogin: boolean
}

export interface Connection {
  id: string
  type: Protocol
  protocol: Protocol
  name: string
  address: string
  status: ConnectionStatus
  error?: string
  routerId?: string
  connectedRouterId?: string
  routerConnected?: boolean
  routerError?: string
  // OSC
  bind?: string
  port?: number
  // OSC / Art-Net: ip:port to send to; empty receives only
  outputAddress?: string
  // MQTT
  host?: string
  topics?: string[]
  clientId?: string
  qos?: number
  keepAlive?: number
  namespace?: string
  authEnabled?: boolean
  username?: string
  password?: string
  // WebSocket (server, client), sACN (receiver, sender, bidirectional)
  mode?: string
  // HTTP
  basePath?: string
  cors?: boolean
  corsOrigins?: string
  // Art-Net / sACN
  subnet?: number
  universe?: number
  // sACN specific
  universes?: number[]
  sourceName?: string
  priority?: number
  multicast?: boolean
  bindAddress?: string
  unicastDestinations?: string[]
  // DMX
  serialPort?: string
  /** How a CAN bus is reached: an slcan adapter on serialPort, SocketCAN (host is the interface), or an adapter behind a TCP serial server. */
  canVia?: 'serial' | 'socketcan' | 'tcp'
  /** An M-Bus: a level converter on a serial port, or a gateway or serial server on TCP. */
  mbusVia?: 'serial' | 'tcp'
  /** Where OPC UA PubSub is heard: UDP (a multicast group or this computer's address), or an MQTT broker. */
  pubsubVia?: 'udp' | 'broker'
  // MIDI
  inputPort?: string
  outputPort?: string
  // HTTP extended
  authToken?: string
  // DMX extended
  dmxInterface?: 'enttec-pro' | 'open-dmx' | 'ftdi' | 'virtual'
  refreshRate?: number
  // Security
  token?: string
  // Industrial: the points, writes on or off, the poll interval in ms, and
  // the protocol's own options by the gateway's names (unit, rack, slot,
  // route, security_policy, group...)
  points?: PointConfig[]
  writes?: boolean
  intervalMs?: number
  device?: Record<string, unknown>
}

export interface SignalEndpoint {
  protocol: AnyProtocol
  address?: string
  midiType?: string
  midiChannel?: number | null
  midiNumber?: number | null
  dmxUniverse?: number | null
  dmxChannel?: number | null
  valueType?: string
  jsonPath?: string
  jsonTemplate?: string
}

export type TransformType = 'direct' | 'scale' | 'invert' | 'clamp' | 'round' | 'threshold' | 'gate' | 'trigger' | 'toggle' | 'expression' | 'javascript' | 'deadzone' | 'smooth' | 'quantize' | 'curve' | 'modulo' | 'negate' | 'power' | 'wasm'

export interface TransformConfig {
  type: TransformType
  scaleInMin?: number
  scaleInMax?: number
  scaleOutMin?: number
  scaleOutMax?: number
  clampMin?: number
  clampMax?: number
  threshold?: number
  expression?: string
  javascriptCode?: string
  // Deadzone
  deadzoneMin?: number
  deadzoneMax?: number
  // Smooth
  smoothFactor?: number
  // Quantize
  quantizeSteps?: number
  // Curve
  curveType?: 'linear' | 'ease-in' | 'ease-out' | 'ease-in-out' | 'exponential' | 'logarithmic'
  // Modulo
  moduloDivisor?: number
  // Power
  powerExponent?: number
  // WASM (LensVM)
  wasmModuleId?: string
  wasmModuleName?: string
  wasmParams?: string
}

// Rules engine
export type RuleTriggerType = 'on_change' | 'on_threshold' | 'on_event' | 'on_interval'
export type RuleActionType = 'set' | 'publish' | 'set_from_trigger' | 'delay'
export type RuleOperator = 'eq' | 'ne' | 'gt' | 'gte' | 'lt' | 'lte'

export interface RuleTrigger {
  type: RuleTriggerType
  address?: string
  threshold?: number
  direction?: 'rising' | 'falling' | 'both'
  /** Fires while the value is above this (the relay's own form). */
  above?: number
  /** Fires while the value is below this. */
  below?: number
  event?: string
  seconds?: number
}

export interface RuleCondition {
  address: string
  operator: RuleOperator
  value: number | string
}

/** How "set from trigger" shapes the value, as the relay's transforms. */
export interface RuleShape {
  type: 'scale' | 'clamp' | 'invert' | 'threshold'
  factor?: number
  offset?: number
  min?: number
  max?: number
  value?: number
  above?: number | string
  below?: number | string
}

export interface RuleAction {
  type: RuleActionType
  address: string
  value?: number | string
  transform?: string
  /** For set_from_trigger: the value is passed on as is without one. */
  shape?: RuleShape
  delayMs?: number
}

export interface Rule {
  id: string
  name: string
  enabled: boolean
  trigger: RuleTrigger
  conditions: RuleCondition[]
  actions: RuleAction[]
  cooldown?: number
}

export interface SignalRoute {
  id: string
  enabled: boolean
  source: SignalEndpoint
  target: SignalEndpoint
  transform: TransformConfig
  /** A patchbay cable shapes its value with this in place of `transform`. */
  shape?: Shape
  /** A patchbay cable: the jacks it runs between ([device id, jack id]). */
  jacks?: { in: [string, string]; out: [string, string] }
}

export interface Signal {
  address?: string
  topic?: string
  value?: any
  protocol?: AnyProtocol
  timestamp?: number
  serverName?: string
  serverPort?: number
  serverAddress?: string
  bridgeId?: string
  forwarded?: boolean
  /** A value the router held from before, not one that just changed. */
  held?: boolean
  originalProtocol?: string
  channel?: number
  note?: number
  cc?: number
  velocity?: number
  universe?: number
}

export interface Device {
  id: string
  name: string
  protocol?: AnyProtocol
  status?: string
  address?: string
  host?: string
  port?: number
}

export interface Token {
  id: string
  name: string
  token: string
  scopes: string[]
  created: string
}

export interface ServerStats {
  id: string
  messagesIn?: number
  messagesOut?: number
  errors?: number
  uptime?: number
}

export interface LogEntry {
  timestamp: string
  level: 'error' | 'warning' | 'info' | 'debug'
  message: string
  source?: string
}

export interface DiagnosticsResult {
  bridgeService: {
    running: boolean
    pid?: number
  }
  system: {
    platform: string
    nodeVersion: string
    electronVersion: string
    uptime: number
    memoryUsage: {
      heapUsed: number
      heapTotal: number
    }
  }
  servers: Array<{
    name: string
    type: string
    status: string
    messagesIn: number
    messagesOut: number
    errors: number
  }>
}

// Notification types
export type NotificationType = 'success' | 'error' | 'warning' | 'info'

export interface Notification {
  id: string
  message: string
  type: NotificationType
  timestamp: number
}

// Config import/export
export interface BridgeConfig {
  version: number
  exportedAt: string
  name: string
  routers: Partial<Router>[]
  servers: Partial<Connection>[]
  mappings: Partial<SignalRoute>[]
}

// Preset types
export interface Preset {
  id: string
  name: string
  description: string
  icon: string
  category: string
  tags: string[]
  servers: Partial<Connection & Router>[]
  mappings: Partial<SignalRoute>[]
}

export interface HealthResult {
  healthy: boolean
  checks: {
    processRunning: boolean
    /** null: not a TCP listener on this computer, so not checked */
    portOpen: boolean | null
    routerConnected: boolean
    lastActivityRecent: boolean
    noRecentErrors: boolean
  }
  status: string
  uptime: number
}

// Electron IPC API shape (from preload)
export interface ClaspAPI {
  getDevices: () => Promise<Device[]>
  scanNetwork: () => Promise<Device[]>
  addServer: (address: string) => Promise<any>
  startServer: (config: any) => Promise<{ id: string }>
  stopServer: (id: string) => Promise<void>
  exportCommands: (setup: { routers: Router[]; connections: Connection[] }) => Promise<{ cli: string; docker: string }>
  getServerLogs: (id: string) => Promise<LogEntry[]>
  testConnection: (address: string) => Promise<{ success: boolean; error?: string }>
  listSerialPorts: () => Promise<Array<{ path: string; name: string }>>
  listMidiPorts: () => Promise<{ inputs: Array<{ id: string; name: string }>; outputs: Array<{ id: string; name: string }> }>
  listNetworkInterfaces: () => Promise<Array<{ address: string; label: string }>>
  getAppSettings: () => Promise<AppSettings>
  getStudioEngine: (id?: string) => Promise<{ engine: 'relay' | 'router'; authPort: number | null; consoleSetup: string | null }>
  setAppSettings: (patch: Partial<AppSettings>) => Promise<AppSettings>
  testSerialPort: (portPath: string) => Promise<{ success: boolean; error?: string }>
  testPortAvailable: (host: string, port: number) => Promise<{ success: boolean; error?: string }>
  getServerStats: (id: string) => Promise<ServerStats>
  getAllServerStats: () => Promise<ServerStats[]>
  healthCheck: (id: string) => Promise<HealthResult | { healthy: false; error: string }>
  runDiagnostics: () => Promise<DiagnosticsResult>
  getBridgeStatus: () => Promise<{ ready: boolean; protocols?: string[] | null }>
  sendTestSignal: (config: any) => Promise<{ success: boolean; error?: string }>
  sendTestSignalBatch: (signals: any[]) => Promise<any>
  routeSignal: (signal: { sourceId?: string; protocol: AnyProtocol; address: string; value: any }) => Promise<{ success: boolean; error?: string }>
  browseDevice?: (connection: Partial<Connection>, at?: string) => Promise<{ success: true; data: Browsed } | { success: false; error: string }>
  sclPoints?: (scl: string, ied?: string, protocol?: 'iec61850' | 'iec61850-goose') => Promise<{ success: true; points: PointConfig[]; options?: Record<string, unknown> } | { success: false; error: string }>
  startLearnMode: (target: string) => Promise<void>
  stopLearnMode: () => Promise<void>
  getAppVersion: () => Promise<string>
  isFirstRun: () => Promise<boolean>
  setFirstRunComplete: () => Promise<void>
  showSaveDialog: (options: any) => Promise<{ canceled: boolean; filePath?: string }>
  showOpenDialog: (options: any) => Promise<{ canceled: boolean; filePaths?: string[] }>
  writeFile: (path: string, content: string) => Promise<{ success: boolean; error?: string }>
  readFile: (path: string) => Promise<{ success: boolean; content?: string; error?: string }>
  // DefraDB
  defraStatus: (url: string) => Promise<{ success: boolean; ok?: boolean; error?: string }>
  defraSavePatch: (url: string, snapshot: DefraSnapshot) => Promise<{ success: boolean; docId?: string | null; error?: string }>
  defraListPatches: (url: string) => Promise<{ success: boolean; patches?: DefraSnapshotInfo[]; error?: string }>
  defraGetPatch: (url: string, patchId: string) => Promise<{ success: boolean; patch?: DefraSnapshot & DefraSnapshotInfo; error?: string }>
  // Events (return cleanup functions)
  onDeviceFound: (callback: (device: Device) => void) => () => void
  onDeviceUpdated: (callback: (device: Device) => void) => () => void
  onDeviceLost: (callback: (deviceId: string) => void) => () => void
  /** Signals in batches: within one, a value is only its newest; `count` is all that came. */
  onSignals: (callback: (batch: { signals: Signal[]; count: number }) => void) => () => void
  onScanStarted: (callback: () => void) => () => void
  onScanComplete: (callback: () => void) => () => void
  onServerStatus: (callback: (status: { id: string; status: string; error?: string }) => void) => () => void
  onServerLog: (callback: (data: { serverId: string; log: LogEntry }) => void) => () => void
  onBridgeEvent: (callback: (data: { bridgeId: string; event: string; data?: string }) => void) => () => void
  onLearnedSignal: (callback: (signal: Signal) => void) => () => void
  onServerStatsUpdate: (callback: (stats: ServerStats[]) => void) => () => void
  onBridgeReady: (callback: (ready: boolean) => void) => () => void
  onBridgeProtocols: (callback: (protocols: string[] | null) => void) => () => void
  onBridgeRouterStatus: (callback: (status: { bridgeId: string; connected: boolean; error?: string; routerId?: string }) => void) => () => void
}

declare global {
  interface Window {
    clasp?: ClaspAPI
  }
}
