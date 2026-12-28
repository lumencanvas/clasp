// Industrial devices in the patchbay: a PLC, a meter, an OPC UA server, a
// building controller, or a broker that Sparkplug B, Zigbee2MQTT, Z-Wave JS
// UI or a LoRaWAN server publishes to. Each runs as a clasp-industrial
// gateway in the bridge service: its points are params under the device's
// namespace, read always, and written only with its writes on. A point
// given in its list is a jack, so cables run to and from it as soon as it
// is set up; a broker's points are learned, and kept as jacks by listening.

import type { Connection, IndustrialProtocol, Signal } from './types'
import type { DeviceJacks, Jack, Side } from './patch-model'
import { endpointOn, isIndustrial } from './patch-model'
import type { PointConfig } from './points'

/**
 * What a signal's cables send. A value the router held from before (the
 * Studio restarting, a router reconnecting) is not a request to write it,
 * so it reaches no industrial device: a setpoint saved before a restart
 * would undo what an operator set on the PLC since. `industrial` holds the
 * gateways' namespaces, so a cable into the router at one of their
 * addresses is held back as well.
 */
export function toSend<T extends { protocol: string; address?: string }>(
  signal: Signal,
  outputs: T[],
  industrial: readonly string[] = []
): T[] {
  if (!signal.held) return outputs
  // A CLASP target under a gateway's namespace is a write to it too.
  const intoGateway = (o: T) =>
    o.protocol === 'clasp' &&
    industrial.some((ns) => o.address === ns || (o.address ?? '').startsWith(`${ns}/`))
  return outputs.filter((o) => !isIndustrial(o.protocol) && !intoGateway(o))
}

/** One kind of industrial device, as the setup sheet offers it. */
export interface Kind {
  protocol: IndustrialProtocol
  title: string
  blurb: string
  tech: string
  preset: Partial<Connection>
}

export const KINDS: Kind[] = [
  {
    protocol: 's7', title: 'Siemens S7 PLC', tech: 'S7 over the network, port 102',
    blurb: 'S7-1200, S7-1500, S7-300 and S7-400, by data block and memory address.',
    preset: { device: { rack: 0, slot: 1 } },
  },
  {
    protocol: 'melsec', title: 'Mitsubishi MELSEC PLC', tech: 'MC protocol (SLMP), the port the PLC opens',
    blurb: 'iQ-R, iQ-F (FX5), Q and L, by device: D100, M0, X1F.',
    preset: {},
  },
  {
    protocol: 'fins', title: 'Omron PLC', tech: 'FINS over UDP or TCP, port 9600',
    blurb: 'CJ2, CP1, CS1, NJ and NX, by memory address: D100, W10.03, E0_100.',
    preset: {},
  },
  {
    protocol: 'logix', title: 'Allen-Bradley controller', tech: 'EtherNet/IP, port 44818',
    blurb: 'ControlLogix, CompactLogix and Micro800, by tag name.',
    preset: {},
  },
  {
    protocol: 'ads', title: 'Beckhoff TwinCAT PLC', tech: 'ADS, port 48898',
    blurb: 'TwinCAT 2 and 3 PLCs and Beckhoff IPCs, by symbol name.',
    preset: {},
  },
  {
    protocol: 'modbus', title: 'Modbus device', tech: 'Modbus TCP or RTU',
    blurb: 'Meters, drives, sensors and PLCs, on the network or on a serial line.',
    preset: { device: { unit: 1 } },
  },
  {
    protocol: 'opcua', title: 'OPC UA server', tech: 'OPC UA',
    blurb: "Kepware, Ignition, or a PLC's own server, by node.",
    preset: {},
  },
  {
    protocol: 'knx', title: 'KNX bus', tech: 'KNXnet/IP, port 3671',
    blurb: 'Lights, blinds, heating and sensors by group address, through an IP interface or router.',
    preset: { port: 3671 },
  },
  {
    protocol: 'iec104', title: 'IEC 104 outstation', tech: 'IEC 60870-5-104, port 2404',
    blurb: 'Substation RTUs and grid gateways: breakers, measurements and counters, by information object.',
    preset: { port: 2404 },
  },
  {
    protocol: 'iec61850', title: 'IEC 61850 IED', tech: 'MMS, port 102',
    blurb: 'Protection relays and bay controllers: measurements and positions with their quality, by report or read; settings; breaker controls.',
    preset: { port: 102 },
  },
  {
    protocol: 'iec61850-goose', title: 'IEC 61850 GOOSE', tech: 'Ethernet multicast on the station bus',
    blurb: "Trips, breaker positions and measurements as protection relays send them, within milliseconds, with quality: from the station's SCD file, read only.",
    preset: {},
  },
  {
    protocol: 'can', title: 'CAN bus', tech: 'slcan adapter or SocketCAN, with a DBC file',
    blurb: 'Vehicles, test benches, machines and battery systems: every signal of a DBC file.',
    preset: { device: { bitrate: 500000 } },
  },
  {
    protocol: 'j1939', title: 'J1939 vehicle bus', tech: 'slcan adapter or SocketCAN, 250 kbit/s',
    blurb: "Trucks, buses, tractors, construction machines, gensets and marine engines: signals by parameter group, and every node's trouble codes.",
    preset: { device: { bitrate: 250000 }, points: [{ name: 'dm1', source: 'DM1', address: 'dm1' }] },
  },
  {
    protocol: 'mbus', title: 'M-Bus meters', tech: 'level converter or M-Bus gateway, 2400 baud',
    blurb: 'Heat, water, gas and electricity meters on a wired M-Bus: energy, volume, flow and temperatures by name, in one unit each.',
    preset: { intervalMs: 60000 },
  },
  {
    protocol: 'canopen', title: 'CANopen network', tech: 'slcan adapter or SocketCAN, 125 kbit/s',
    blurb: 'I/O modules, drives, encoders and sensors on a CANopen network: objects by index or EDS name, PDOs as they come, each node\'s state and emergencies.',
    preset: { device: { bitrate: 125000 } },
  },
  {
    protocol: 'bacnet', title: 'BACnet device', tech: 'BACnet/IP, port 47808',
    blurb: 'Building controllers, air handlers, VAV boxes and meters, by object.',
    preset: {},
  },
  {
    protocol: 'sparkplug', title: 'Sparkplug B broker', tech: 'Sparkplug B on MQTT',
    blurb: "Edge nodes on an MQTT broker: their metrics come in by name, no point list needed.",
    preset: { host: 'localhost', port: 1883 },
  },
  {
    protocol: 'mtconnect', title: 'CNC machines (MTConnect)', tech: 'MTConnect agent, HTTP port 5000',
    blurb: "Mills, lathes and their alarms through the machine's agent: every data item learned, read only.",
    preset: { port: 5000 },
  },
  {
    protocol: 'opcua-pubsub', title: 'OPC UA PubSub', tech: 'UADP on UDP multicast, or UADP and JSON on MQTT',
    blurb: "Data sets that controllers and gateways publish: every field heard, named by the publisher's metadata, read only.",
    preset: {},
  },
]

/**
 * Devices on a radio network, through the program that runs it and puts
 * them on an MQTT broker. Each device, group or node is learned with its
 * points: no point list.
 */
export const WIRELESS_KINDS: Kind[] = [
  {
    protocol: 'zigbee2mqtt', title: 'Zigbee devices', tech: 'Zigbee2MQTT on MQTT',
    blurb: 'Sensors, buttons, bulbs, plugs and groups, with their types and ranges.',
    preset: { host: 'localhost', port: 1883 },
  },
  {
    protocol: 'zwave-js-ui', title: 'Z-Wave devices', tech: 'Z-Wave JS UI on MQTT',
    blurb: 'Every node and value, with what each write did on the node.',
    preset: { host: 'localhost', port: 1883 },
  },
  {
    protocol: 'chirpstack', title: 'LoRaWAN on ChirpStack', tech: 'ChirpStack MQTT integration',
    blurb: "Each uplink's decoded fields and the radio's view, and downlinks.",
    preset: { host: 'localhost', port: 1883 },
  },
  {
    protocol: 'ttn', title: 'LoRaWAN on The Things Stack', tech: 'The Things Network or Stack, MQTT',
    blurb: 'An application\'s devices, with an API key from its MQTT integration.',
    preset: { host: 'mqtts://eu1.cloud.thethings.network' },
  },
]

/** Every kind of device the gateways run, as the setup sheet finds one. */
export const ALL_KINDS: Kind[] = [...KINDS, ...WIRELESS_KINDS]

/** What the device is called in a sentence: "the PLC", "the server". */
export function deviceNoun(protocol: string): string {
  switch (protocol) {
    case 's7': return 'PLC'
    case 'melsec': return 'PLC'
    case 'fins': return 'PLC'
    case 'logix': return 'controller'
    case 'ads': return 'PLC'
    case 'opcua': return 'server'
    case 'knx': return 'interface'
    case 'iec104': return 'station'
    case 'iec61850': return 'IED'
    case 'can':
    case 'j1939':
    case 'mbus':
      return 'bus'
    case 'canopen':
    case 'opcua-pubsub':
    case 'iec61850-goose':
      return 'network'
    case 'mtconnect': return 'agent'
    case 'sparkplug':
    case 'zigbee2mqtt':
    case 'zwave-js-ui':
    case 'chirpstack':
    case 'ttn':
      return 'broker'
    default: return 'device'
  }
}

/** Whether the device can be looked through for points. */
export function browses(protocol: string): boolean {
  return protocol === 'opcua' || protocol === 'logix' || protocol === 'ads' || protocol === 'bacnet' || protocol === 'mbus' || protocol === 'canopen' || protocol === 'iec61850' || protocol === 'iec61850-goose'
}

/** The gateways that learn their points: from the broker, an MTConnect agent's probe, or what PubSub publishers send. */
export const LEARNS: readonly string[] = ['sparkplug', 'zigbee2mqtt', 'zwave-js-ui', 'chirpstack', 'ttn', 'mtconnect', 'opcua-pubsub']

/** Whether the gateway takes a point list (one on a broker learns its points). */
export function hasPoints(protocol: string): boolean {
  return !LEARNS.includes(protocol)
}

function access(p: PointConfig): string {
  return String(p.access ?? 'read').trim().toLowerCase()
}

export function readable(p: PointConfig): boolean {
  return !['write', 'w', 'wo', 'writeonly'].includes(access(p))
}

export function writable(p: PointConfig): boolean {
  return ['write', 'w', 'wo', 'writeonly', 'readwrite', 'rw', 'read-write', 'read_write'].includes(access(p))
}

/** A point's address under the namespace: its address, else its name. */
export function pointPath(p: PointConfig): string {
  // Trimmed at both ends, as the gateway trims it.
  return `/${String(p.address || p.name).trim().replace(/^\/+|\/+$/g, '')}`
}

/**
 * What a gateway's `_quality/<key>` and `doubtful` call the point at
 * `address`: a listed point's name, or for a gateway that learns its
 * points (a Sparkplug metric, a Zigbee device's property) its address
 * under the namespace `ns`. None when the address is not one of its points.
 */
export function qualityKey(c: Partial<Connection>, ns: string, address: string): string | undefined {
  if (hasPoints(String(c.protocol || c.type))) return c.points?.find((p) => `${ns}${pointPath(p)}` === address)?.name
  return address.startsWith(`${ns}/`) ? address.slice(ns.length + 1) : undefined
}

/**
 * The jacks a device's points make: each readable point an input, and
 * each writable one an output. A point's range is the jack's, so a cable
 * scales to it; with none, a switch is 0 to 1 and a number 0 to 100.
 */
export function pointJacks(c: Partial<Connection>): { inputs: Omit<Jack, 'id'>[]; outputs: Omit<Jack, 'id'>[] } {
  const inputs: Omit<Jack, 'id'>[] = []
  const outputs: Omit<Jack, 'id'>[] = []
  for (const p of c.points ?? []) {
    if (!p.name) continue
    const [min, max] = p.range ?? (p.type === 'bool' ? [0, 1] : [0, 100])
    const jack = { name: p.name, type: 'value' as const, min, max, unit: p.unit ?? '' }
    const at = { address: pointPath(p) }
    if (readable(p)) inputs.push({ ...jack, endpoint: endpointOn(c, 'in', at) })
    if (writable(p)) outputs.push({ ...jack, endpoint: endpointOn(c, 'out', at) })
  }
  return { inputs, outputs }
}

export interface JackPlan {
  add: { side: Side; jack: Omit<Jack, 'id'> }[]
  update: { side: Side; id: string; change: Partial<Omit<Jack, 'id'>> }[]
  remove: { side: Side; id: string }[]
}

/**
 * How a device's jacks follow its points when it is saved: a new point
 * gets a jack, a point removed loses its own, and a point whose name,
 * range or unit changed takes its jack along. Jacks added by hand, at
 * addresses no point had, are left as they are.
 */
export function planPointJacks(have: DeviceJacks, before: Partial<Connection> | undefined, after: Partial<Connection>): JackPlan {
  const plan: JackPlan = { add: [], update: [], remove: [] }
  const was = before ? pointJacks(before) : { inputs: [], outputs: [] }
  const now = pointJacks(after)
  for (const side of ['in', 'out'] as Side[]) {
    const key = side === 'in' ? 'inputs' : 'outputs'
    const existing = new Map(have[key].map((j) => [j.endpoint.address, j]))
    const old = new Map(was[key].map((j) => [j.endpoint.address, j]))
    const wanted = new Map(now[key].map((j) => [j.endpoint.address, j]))
    for (const [address, jack] of wanted) {
      const there = existing.get(address)
      if (!there) {
        plan.add.push({ side, jack })
        continue
      }
      const prior = old.get(address)
      const changed = prior && (prior.name !== jack.name || prior.min !== jack.min || prior.max !== jack.max || prior.unit !== jack.unit)
      if (changed) plan.update.push({ side, id: there.id, change: { name: jack.name, min: jack.min, max: jack.max, unit: jack.unit } })
    }
    for (const address of old.keys()) {
      const there = existing.get(address)
      if (there && !wanted.has(address)) plan.remove.push({ side, id: there.id })
    }
  }
  return plan
}

/** What a gateway publishes about itself at `<namespace>/_status`. */
export interface GatewayStatus {
  state: string
  error?: string | null
  points?: number
  /** Points not read. */
  bad?: number
  /** Points read, but whose values are in doubt, by name. */
  doubtful?: string[]
  last_write?: { point: string; ok: boolean; why?: string | null }
  /** Devices it knows of, for a gateway on a radio network. */
  devices?: number
  /** Of those, the ones offline or not heard from in time. */
  offline?: number
}

/** A `_status` value, when `v` is one. */
export function readStatus(v: unknown): GatewayStatus | null {
  if (!v || typeof v !== 'object' || Array.isArray(v)) return null
  const s = v as Record<string, any>
  if (typeof s.state !== 'string') return null
  // Only names are in doubt: anything else there is dropped.
  if (s.doubtful !== undefined) {
    const names = Array.isArray(s.doubtful) ? s.doubtful.filter((d: unknown) => typeof d === 'string') : []
    return { ...s, doubtful: names } as GatewayStatus
  }
  return s as GatewayStatus
}

/**
 * What a device card says of a running gateway: its dot and words, the
 * problem to show on its face when the device is down, and a note for
 * bad points or a refused write. Null while it has said nothing.
 */
export function gatewaySays(s: GatewayStatus | undefined, protocol: string): {
  cls: string
  text: string
  problem?: { title: string; hint: string }
  note?: string
} | null {
  if (!s) return null
  const noun = deviceNoun(protocol)
  const refused = s.last_write && !s.last_write.ok ? `A write to ${s.last_write.point} was refused${s.last_write.why ? `: ${s.last_write.why}` : ''}` : undefined
  switch (s.state) {
    case 'connecting':
      return { cls: 'busy', text: `Connecting to the ${noun}` }
    case 'down':
      // The broker answers, and says the program behind it is offline.
      if (s.error && /says it is offline$/.test(s.error)) {
        return {
          cls: 'bad',
          text: s.error,
          problem: { title: s.error, hint: 'Check that it is running and has its radio. Its values are kept, marked offline, until it is back.' },
        }
      }
      return {
        cls: 'bad',
        text: `The ${noun} does not answer`,
        problem: { title: `The ${noun} does not answer`, hint: s.error || `Check its address, and that this computer can reach the ${noun}.` },
      }
    case 'up': {
      if (typeof s.devices === 'number') return devicesSay(s, refused)
      const bad = s.bad ?? 0
      const doubtful = s.doubtful?.length ?? 0
      const of = s.points ? ` of ${s.points}` : ''
      const inDoubt = doubtful ? `${doubtful} ${doubtful === 1 ? 'value is' : 'values are'} in doubt.` : ''
      if (bad > 0) {
        // 1 of 5 points is; 2 of 5 points are; 1 point is.
        const counted = `${bad}${of} ${bad === 1 && !of ? 'point' : 'points'}`
        const notRead = `${counted} ${bad === 1 ? 'is' : 'are'} not read.`
        return { cls: 'warn', text: `${counted} not read`, note: refused ?? [notRead, inDoubt, 'Hover one for why.'].filter(Boolean).join(' ') }
      }
      return {
        cls: 'live',
        text: s.points ? `Reading ${s.points} ${s.points === 1 ? 'point' : 'points'}` : 'Working',
        note: refused ?? (inDoubt ? `${inDoubt} Hover one for why.` : undefined),
      }
    }
    default:
      return null
  }
}

/**
 * A gateway on a radio network counts devices: a device offline makes its
 * points bad, so the card says which matters, the devices.
 */
function devicesSay(s: GatewayStatus, refused: string | undefined): { cls: string; text: string; note?: string } {
  const devices = s.devices ?? 0
  const offline = s.offline ?? 0
  const doubtful = s.doubtful?.length ?? 0
  const inDoubt = doubtful ? `${doubtful} ${doubtful === 1 ? 'value is' : 'values are'} in doubt. Hover one for why.` : undefined
  if (!devices) return { cls: 'busy', text: 'Waiting for its devices', note: refused ?? s.error ?? undefined }
  const counted = `${devices} ${devices === 1 ? 'device' : 'devices'}`
  if (offline > 0) {
    return {
      cls: 'warn',
      text: `${offline} of ${counted} offline`,
      note: refused ?? `${offline === 1 ? 'A device is' : `${offline} devices are`} offline or not heard from: ${offline === 1 ? 'its' : 'their'} points are not read.`,
    }
  }
  return { cls: 'live', text: counted, note: refused ?? inDoubt }
}
