// The patchbay's model over the bridge's connections and routes.
//
// A device is a connection (or the Studio itself: anything on the router).
// It shows on the left when it can send and on the right when it can
// receive. A jack is one signal of a device, held as the same endpoint a
// signal route uses. A cable is a signal route with a shape and the two
// jacks it joins, so the route engine runs cables as it runs routes.

import type { Connection, Protocol, SignalEndpoint, SignalRoute } from './types'
import type { SigType } from './signal-types'
import { defaultShape } from './shape'
import { defaultNamespaces, namespaceOf, underNamespace } from './signal-address'

/** The device id of the Studio: the router's own address space. */
export const STUDIO = 'studio'

export interface Jack {
  id: string
  name: string
  endpoint: SignalEndpoint
  type: SigType
  min: number
  max: number
  unit: string
}

export interface DeviceJacks {
  inputs: Jack[]
  outputs: Jack[]
}

export type Side = 'in' | 'out'

/** Whether `c` brings signals in to the router. */
export function sends(c: Pick<Connection, 'protocol' | 'type' | 'inputPort' | 'mode' | 'port'>): boolean {
  switch (c.protocol || c.type) {
    case 'midi': return !!c.inputPort
    case 'dmx': return false
    // On port 0 it listens where no desk will find it: an output only.
    case 'artnet': return Number(c.port ?? 6454) !== 0
    case 'sacn': return (c.mode ?? 'receiver') !== 'sender'
    default: return true
  }
}

/** Whether `c` takes signals from the router out to its device. */
export function receives(c: Pick<Connection, 'protocol' | 'type' | 'outputPort' | 'outputAddress' | 'mode' | 'writes'>): boolean {
  if (isIndustrial(c.protocol || c.type)) return c.writes === true
  switch (c.protocol || c.type) {
    case 'midi': return !!c.outputPort
    case 'osc':
    case 'artnet': return !!c.outputAddress
    case 'sacn': return (c.mode ?? 'receiver') !== 'receiver'
    default: return true
  }
}

export function jackKey(deviceId: string, jackId: string): string {
  return `${deviceId}:${jackId}`
}

let counter = 0
export function newId(prefix: string): string {
  counter = (counter + 1) % 1e6
  return `${prefix}${Date.now().toString(36)}${counter.toString(36)}`
}

/** A cable from one jack to another, with shaping set from their ranges. */
export function makeCable(
  from: { device: string; jack: Jack },
  to: { device: string; jack: Jack }
): SignalRoute {
  const shape = defaultShape(from.jack, to.jack)
  // A hit has nothing to scale: it lands as the target's top value, and a
  // release (a note off, a 0) as its bottom one.
  if (from.jack.type === 'hit') {
    shape.asSwitch = true
    shape.threshold = 0.001
  }
  return {
    id: newId('c'),
    enabled: true,
    source: { ...from.jack.endpoint },
    target: { ...to.jack.endpoint },
    transform: { type: 'direct' },
    shape,
    jacks: { in: [from.device, from.jack.id], out: [to.device, to.jack.id] },
  }
}

/** Whether two endpoints name the same control or target. */
export function sameEndpoint(a: SignalEndpoint, b: SignalEndpoint): boolean {
  return a.protocol === b.protocol
    && (a.address ?? '') === (b.address ?? '')
    && (a.midiType ?? null) === (b.midiType ?? null)
    && (a.midiChannel ?? null) === (b.midiChannel ?? null)
    && (a.midiNumber ?? null) === (b.midiNumber ?? null)
}

export function isCable(route: SignalRoute): route is SignalRoute & { jacks: NonNullable<SignalRoute['jacks']> } {
  return !!route.jacks
}

/** `Stage lights` to `stage-lights`, for namespaces. */
export function slug(text: string): string {
  return text.toLowerCase().normalize('NFKD').replace(/[^a-z0-9]+/g, '-').replace(/^-+|-+$/g, '').slice(0, 32) || 'device'
}

/**
 * A namespace for a new device of `protocol`: `/osc/resolume`. Each device
 * gets its own, so two OSC apps never receive each other's values.
 */
export function namespaceFor(protocol: Protocol, name: string, taken: string[]): string {
  const base = `${defaultNamespaces[protocol] ?? `/${protocol}`}/${slug(name)}`
  let ns = base
  for (let n = 2; taken.some((t) => t === ns || t.startsWith(`${ns}/`) || ns.startsWith(`${t}/`)); n++) {
    ns = `${base}-${n}`
  }
  return ns
}

/** What a device of `protocol` is called in plain words. */
export const KIND_NAMES: Record<string, string> = {
  midi: 'MIDI device',
  osc: 'OSC app',
  artnet: 'Art-Net',
  sacn: 'sACN',
  dmx: 'DMX interface',
  mqtt: 'MQTT',
  websocket: 'WebSocket',
  socketio: 'Socket.IO',
  http: 'HTTP',
  modbus: 'Modbus device',
  'modbus-rtu': 'Modbus RTU device',
  opcua: 'OPC UA server',
  s7: 'Siemens S7 PLC',
  melsec: 'Mitsubishi MELSEC PLC',
  fins: 'Omron PLC',
  knx: 'KNX bus',
  iec104: 'IEC 104 outstation',
  iec61850: 'IEC 61850 IED',
  'iec61850-goose': 'IEC 61850 GOOSE',
  can: 'CAN bus',
  j1939: 'J1939 bus',
  canopen: 'CANopen network',
  mbus: 'M-Bus meters',
  logix: 'Allen-Bradley Logix controller',
  ads: 'Beckhoff TwinCAT PLC',
  bacnet: 'BACnet device',
  sparkplug: 'Sparkplug B broker',
  zigbee2mqtt: 'Zigbee2MQTT',
  'zwave-js-ui': 'Z-Wave JS UI',
  chirpstack: 'ChirpStack',
  ttn: 'The Things Stack',
  mtconnect: 'MTConnect agent',
  'opcua-pubsub': 'OPC UA PubSub',
  clasp: 'CLASP router',
}

/**
 * The gateways of clasp-industrial: a PLC, a meter, a building controller,
 * a broker that Sparkplug B, Zigbee2MQTT, Z-Wave JS UI or a LoRaWAN
 * server publishes to, an MTConnect agent, OPC UA PubSub publishers, or a
 * substation's GOOSE.
 * Each is read always, and written only with its writes on.
 */
export const INDUSTRIAL: readonly Protocol[] = [
  'modbus', 'modbus-rtu', 'opcua', 's7', 'melsec', 'fins', 'knx', 'iec104', 'iec61850', 'iec61850-goose', 'can', 'j1939', 'canopen', 'mbus', 'logix', 'ads', 'bacnet', 'sparkplug',
  'zigbee2mqtt', 'zwave-js-ui', 'chirpstack', 'ttn', 'mtconnect', 'opcua-pubsub',
]

export function isIndustrial(protocol: string | undefined): boolean {
  return INDUSTRIAL.includes(protocol as Protocol)
}

/** An endpoint as one line, for Pro: `/midi/launch/ch/0/cc/16`, `universe 0 channel 3`. */
export function endpointLabel(e: { protocol: string; address?: string; midiType?: string; midiChannel?: number | null; midiNumber?: number | null; dmxUniverse?: number | null; dmxChannel?: number | null }): string {
  const parts: string[] = []
  if (e.address) parts.push(e.address)
  if (e.protocol === 'midi' && !e.address) {
    parts.push(`${e.midiType ?? 'cc'} ${e.midiNumber ?? '*'} ch ${e.midiChannel ?? 1}`)
  } else if (e.protocol === 'midi' && typeof e.midiNumber === 'number') {
    parts.push(`note ${e.midiNumber}`)
  }
  if (['artnet', 'sacn', 'dmx'].includes(e.protocol) && !e.address) {
    parts.push(`universe ${e.dmxUniverse ?? 'default'} channel ${e.dmxChannel ?? '?'}`)
  }
  return parts.join(' ') || e.protocol
}

/** The universe a DMX style connection sends on when a jack names none. */
export function universeOf(c: Partial<Connection>): number {
  const protocol = c.protocol || c.type
  if (protocol === 'artnet') return ((c.subnet ?? 0) << 4) | (c.universe ?? 0)
  if (protocol === 'sacn') return c.universes?.[0] ?? c.universe ?? 1
  return c.universe ?? 0
}

/**
 * A full endpoint for a jack on connection `c`: addresses go under the
 * connection's own namespace, so a cable reaches that device and no other
 * of the same protocol.
 */
export function endpointOn(
  c: Partial<Connection> | null,
  side: Side,
  partial: Omit<SignalEndpoint, 'protocol'>
): SignalEndpoint {
  if (!c) return { ...partial, protocol: 'clasp', address: partial.address ?? '/' }
  const protocol = (c.protocol || c.type) as Protocol
  const ns = namespaceOf(protocol, c.namespace)
  const e: SignalEndpoint = { ...partial, protocol }
  if (side === 'in') {
    e.address = partial.address ? underNamespace(ns, partial.address) : `${ns}/**`
    return e
  }
  if (['artnet', 'sacn', 'dmx'].includes(protocol) && typeof partial.dmxChannel === 'number') {
    const u = typeof partial.dmxUniverse === 'number' ? partial.dmxUniverse : universeOf(c)
    e.dmxUniverse = u
    e.address = `${ns}/${u}/${partial.dmxChannel}`
    return e
  }
  if (protocol === 'midi' && typeof partial.midiNumber === 'number') {
    const ch = (partial.midiChannel ?? 1) - 1
    const note = partial.midiType === 'noteon' || partial.midiType === 'noteoff'
    e.address = note ? `${ns}/default/ch/${ch}/note` : `${ns}/default/ch/${ch}/cc/${partial.midiNumber}`
    return e
  }
  e.address = underNamespace(ns, partial.address ?? '/value')
  return e
}
