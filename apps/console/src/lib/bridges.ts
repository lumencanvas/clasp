// Bridges the relay runs: the shapes the API sends and words for them.
// See crates/clasp-bridge-host for what each field means.

import { ago } from './format'

export interface OptionInfo {
  key: string
  kind: 'text' | 'number' | 'flag' | 'list' | 'choice' | 'json' | 'file' | 'points'
  choices?: string[]
  help: string
  secret?: boolean
}

export interface ProtocolInfo {
  name: string
  title: string
  addr_kind: 'bind' | 'broker' | 'url' | 'device' | 'serial' | 'midi'
  default_addr: string | null
  takes_output: boolean
  namespace: string
  options: OptionInfo[]
  /** Its device can be looked through for points (POST /api/bridge-browse). */
  browses?: boolean
}

export interface HostedBridge {
  id: string
  label?: string
  protocol: string
  addr?: string
  output?: string
  options?: Record<string, unknown>
  enabled?: boolean
}

export interface Reach {
  listens?: string
  every_interface: boolean
  connects?: string
  device?: string
  sends?: string
  clients_write: boolean
  files?: string
}

/** What a check gives: what it would open, and whether its address is taken now. */
export interface Checked extends Reach {
  taken?: string
}

export interface Counts {
  to_router: number
  from_router: number
  last_to_router?: number
  last_from_router?: number
  dropped: number
  output_errors: number
  router_errors: number
}

export type Link = { state: 'up'; since: number } | { state: 'down'; since: number; reason: string | null }

export interface Status {
  id: string
  state: 'off' | 'starting' | 'running' | 'retrying' | 'failed'
  since?: number
  error?: string
  retry_at?: number
  restarts: number
  namespace?: string
  link?: Link
  last_error?: { at: number; text: string }
  counts: Counts
  reach: Reach
}

export interface BridgeView { settings: HostedBridge; status: Status | null }

export interface BridgesBody {
  hosting: boolean
  file: string | null
  protocols: ProtocolInfo[]
  bridges: BridgeView[]
  addresses: string[]
}

/** A serial port; `usb` says what a USB device reports itself to be. */
export interface SerialPort { path: string; usb?: string }
/** Ports on the relay's machine, USB serial ports first. */
export interface Devices { serial_ports: SerialPort[]; midi_inputs: string[]; midi_outputs: string[] }

/** How a secret option the relay keeps is shown: its value is not sent. */
export const KEPT = { kept: true }
export const isKept = (v: unknown): boolean => !!v && typeof v === 'object' && (v as { kept?: unknown }).kept === true

/** A pill's class and words for a bridge's state. */
export function stateOf(b: BridgeView, now: number): { cls: string; text: string } {
  const s = b.status
  if (b.settings.enabled === false) return { cls: '', text: 'Off' }
  if (!s) return { cls: '', text: 'Not started' }
  switch (s.state) {
    case 'running':
      return { cls: 'ok', text: 'Running' }
    case 'starting':
      return { cls: 'teal', text: 'Starting' }
    case 'retrying': {
      const wait = s.retry_at ? Math.max(0, Math.ceil((s.retry_at - now) / 1000)) : 0
      return { cls: 'warn', text: wait > 0 ? `Trying again in ${wait} s` : 'Trying again' }
    }
    case 'failed':
      return { cls: 'bad', text: 'Stopped: settings' }
    default:
      return { cls: '', text: 'Off' }
  }
}

/** What a bridge opens, in lines a person reads. */
export function reachLines(r: Reach): string[] {
  const lines: string[] = []
  if (r.listens) lines.push(`Listens on ${r.listens}${r.every_interface ? ', every network interface' : ''}`)
  if (r.connects) lines.push(`Connects to ${r.connects}`)
  if (r.device) lines.push(`Uses ${r.device}`)
  if (r.sends) lines.push(`Sends to ${r.sends}`)
  if (r.files) lines.push(`Keeps its certificates in ${r.files}`)
  return lines
}

/** Messages one way, and when the last went. */
export function flow(n: number, last: number | undefined): string {
  return `${n.toLocaleString()}${last ? `, last ${ago(last)}` : ''}`
}

/** An id for a new bridge of `protocol` that none of `taken` has. */
export function freshId(protocol: string, taken: string[]): string {
  for (let i = 1; ; i++) {
    const id = `${protocol}-${i}`
    if (!taken.includes(id)) return id
  }
}
