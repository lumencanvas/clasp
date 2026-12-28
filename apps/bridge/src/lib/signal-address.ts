// Addresses on the router: the namespace each protocol's connection uses,
// and the universe, channel or MIDI number an address names.
import type { AnyProtocol } from './types'

/** The same as in electron/ipc/connection-io.js (a test compares them). */
export const defaultNamespaces: Record<string, string> = {
  osc: '/osc',
  midi: '/midi',
  artnet: '/artnet',
  sacn: '/sacn',
  dmx: '/dmx',
  mqtt: '/mqtt',
  websocket: '/ws',
  http: '/http',
  socketio: '/socketio',
  modbus: '/modbus',
  'modbus-rtu': '/modbus',
  opcua: '/opcua',
  s7: '/s7',
  melsec: '/melsec',
  fins: '/fins',
  knx: '/knx',
  iec104: '/iec104',
  iec61850: '/iec61850',
  'iec61850-goose': '/goose',
  can: '/can',
  j1939: '/j1939',
  canopen: '/canopen',
  mbus: '/mbus',
  logix: '/logix',
  ads: '/ads',
  bacnet: '/bacnet',
  sparkplug: '/sparkplug',
  zigbee2mqtt: '/zigbee',
  'zwave-js-ui': '/zwave',
  chirpstack: '/lorawan',
  ttn: '/ttn',
  mtconnect: '/mtconnect',
  'opcua-pubsub': '/pubsub',
}

export function namespaceOf(protocol: AnyProtocol, configured?: string): string {
  const fallback = defaultNamespaces[protocol] ?? ''
  // The Socket.IO form's namespace is the Socket.IO one.
  if (protocol === 'socketio') return fallback
  const given = (configured ?? '').trim().replace(/\/+$/, '')
  if (!given) return fallback
  return given.startsWith('/') ? given : `/${given}`
}

export function isUnder(namespace: string, address: string): boolean {
  return address.startsWith(`${namespace}/`)
}

/** `address` below `namespace`, with the namespace put in front if missing. */
export function underNamespace(namespace: string, address: string): string {
  const path = address.startsWith('/') ? address : `/${address}`
  return isUnder(namespace, path) ? path : `${namespace}${path}`
}

export interface DmxPlace {
  universe: number
  channel: number
}

/** Universe and channel: the last two segments of `/artnet/0/1`. */
export function dmxPlace(address: string): DmxPlace | null {
  const m = address.match(/\/(\d+)\/(\d+)$/)
  return m ? { universe: Number(m[1]), channel: Number(m[2]) } : null
}

export type MidiKind = 'noteon' | 'noteoff' | 'cc' | 'pitchbend' | 'program'

export interface MidiPlace {
  kind: MidiKind
  /** 1 to 16, as the forms show it; the address has 0 to 15. */
  channel: number
  /** The note or controller number. */
  number?: number
}

/** What a MIDI address names; a note's number is in its value. */
export function midiPlace(address: string, value?: any): MidiPlace | null {
  const m = address.match(/\/ch\/(\d+)\/(?:cc\/(\d+)|(bend|program|note))$/)
  if (!m) return null
  const channel = Number(m[1]) + 1
  if (m[2] !== undefined) return { kind: 'cc', channel, number: Number(m[2]) }
  if (m[3] === 'bend') return { kind: 'pitchbend', channel }
  if (m[3] === 'program') return { kind: 'program', channel }
  const on = value?.on ?? (value?.velocity ?? 0) > 0
  return { kind: on ? 'noteon' : 'noteoff', channel, number: value?.note }
}
