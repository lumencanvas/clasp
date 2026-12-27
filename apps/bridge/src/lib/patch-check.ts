// What a patch file or a DefraDB snapshot may put on the board. Either can
// come from anyone, so nothing is taken on trust: a device must be one of
// the protocols a person can add (never a router, which would start a relay
// with whatever flags the file chose), keeps only the settings a device
// has, and every jack and cable has the shape the route engine reads.

import type { Connection, Protocol, SignalRoute } from './types'
import type { DeviceJacks, Jack } from './patch-model'
import { INDUSTRIAL, isIndustrial } from './patch-model'
import { SIG_TYPES } from './signal-types'
import { readIndustrial } from './industrial-check'

export const DEVICE_PROTOCOLS: readonly Protocol[] = [
  'osc', 'midi', 'artnet', 'sacn', 'dmx', 'mqtt', 'websocket', 'socketio', 'http', ...INDUSTRIAL,
]

// The settings a saved device keeps (see saveConnections), less secrets,
// live state and the router, which is always this Studio.
const TEXT = [
  'name', 'address', 'bind', 'host', 'outputAddress', 'clientId', 'namespace', 'username',
  'mode', 'basePath', 'corsOrigins', 'sourceName', 'bindAddress', 'serialPort',
  'inputPort', 'outputPort', 'dmxInterface',
] as const
const NUMBERS = ['port', 'qos', 'keepAlive', 'subnet', 'universe', 'priority', 'refreshRate'] as const
const FLAGS = ['authEnabled', 'cors', 'multicast'] as const

const isText = (v: unknown): v is string => typeof v === 'string' && v.length <= 4096
const isNumber = (v: unknown): v is number => typeof v === 'number' && Number.isFinite(v)
const isObject = (v: unknown): v is Record<string, any> => !!v && typeof v === 'object' && !Array.isArray(v)

/** A device from a file, with only what a device may have; or null. */
export function readDevice(d: unknown): Partial<Connection> | null {
  if (!isObject(d) || !isText(d.id) || !d.id) return null
  const protocol = d.protocol ?? d.type
  if (!DEVICE_PROTOCOLS.includes(protocol)) return null
  if (d.type !== undefined && d.type !== protocol) return null
  const out: Record<string, unknown> = { id: d.id, type: protocol, protocol }
  for (const k of TEXT) if (isText(d[k])) out[k] = d[k]
  for (const k of NUMBERS) if (isNumber(d[k])) out[k] = d[k]
  for (const k of FLAGS) if (typeof d[k] === 'boolean') out[k] = d[k]
  if (Array.isArray(d.topics)) out.topics = d.topics.filter(isText)
  if (Array.isArray(d.unicastDestinations)) out.unicastDestinations = d.unicastDestinations.filter(isText)
  if (Array.isArray(d.universes)) out.universes = d.universes.filter(isNumber)
  if (isIndustrial(protocol)) readIndustrial(d, out)
  if (!isText(out.name)) out.name = String(protocol).toUpperCase()
  return out as Partial<Connection>
}

function readEndpoint(e: unknown): boolean {
  return isObject(e) && isText(e.protocol)
}

function readJack(j: unknown): Jack | null {
  if (!isObject(j) || !isText(j.id) || !readEndpoint(j.endpoint)) return null
  return {
    id: j.id,
    name: isText(j.name) ? j.name : j.id,
    endpoint: j.endpoint,
    type: j.type in SIG_TYPES ? j.type : 'value',
    min: isNumber(j.min) ? j.min : 0,
    max: isNumber(j.max) ? j.max : 1,
    unit: isText(j.unit) ? j.unit : '',
  }
}

/** Every device's jacks that the route engine can read; others are left out. */
export function readJacks(v: unknown): Record<string, DeviceJacks> {
  const out: Record<string, DeviceJacks> = {}
  if (!isObject(v)) return out
  for (const [id, j] of Object.entries(v)) {
    if (!isObject(j) || id === '__proto__') continue
    const list = (x: unknown) => (Array.isArray(x) ? x.map(readJack).filter((k): k is Jack => !!k) : [])
    out[id] = { inputs: list(j.inputs), outputs: list(j.outputs) }
  }
  return out
}

const isPlug = (p: unknown): p is [string, string] =>
  Array.isArray(p) && p.length === 2 && isText(p[0]) && isText(p[1])

/** A cable or route the engine can run, or null. */
export function readRoute(r: unknown): SignalRoute | null {
  if (!isObject(r) || !isText(r.id)) return null
  if (!readEndpoint(r.source) || !readEndpoint(r.target)) return null
  if (!isObject(r.transform) || !isText(r.transform.type)) return null
  if (r.jacks !== undefined && !(isObject(r.jacks) && isPlug(r.jacks.in) && isPlug(r.jacks.out))) return null
  if (r.shape !== undefined && !isObject(r.shape)) return null
  return r as SignalRoute
}
