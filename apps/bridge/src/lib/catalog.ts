// What the add picker offers: plain categories of things to plug in, never
// a protocol list. Each one is a protocol with sensible settings, which the
// setup sheet shows in full in Pro.

import type { Connection, Protocol } from './types'
import type { Side } from './patch-model'
import { KINDS, WIRELESS_KINDS, type Kind } from './industrial'

export type Icon =
  | 'keys' | 'tablet' | 'desk' | 'sensor' | 'globe' | 'hook' | 'studio' | 'factory'
  | 'bulb' | 'plug' | 'synth' | 'screen' | 'wave' | 'home' | 'mesh'

export interface Category {
  id: string
  side: Side
  title: string
  blurb: string
  /** The protocol under it, shown small. */
  tech: string
  icon: Icon
  /** No protocol: the Studio or the test signals. */
  protocol?: Protocol
  preset?: Partial<Connection>
  /** For a category of several protocols: the setup sheet asks which first. */
  kinds?: Kind[]
  /** Not yet possible: shown, not chosen. */
  later?: string
}

export const CATEGORIES: Category[] = [
  {
    id: 'controller', side: 'in', icon: 'keys', protocol: 'midi', tech: 'MIDI',
    title: 'Instrument or controller', blurb: 'Keyboards, pad grids, knobs and faders.',
  },
  {
    id: 'app', side: 'in', icon: 'tablet', protocol: 'osc', tech: 'OSC',
    title: 'App or tablet', blurb: 'TouchOSC, Lemur, a phone, anything that speaks OSC.',
    preset: { bind: '0.0.0.0', port: 9000 },
  },
  {
    id: 'desk', side: 'in', icon: 'desk', protocol: 'artnet', tech: 'Art-Net',
    title: 'Lighting desk', blurb: 'A console or software sending Art-Net.',
    preset: { host: '0.0.0.0', port: 6454 },
  },
  {
    id: 'desk-sacn', side: 'in', icon: 'desk', protocol: 'sacn', tech: 'sACN',
    title: 'Lighting desk on sACN', blurb: 'A console sending E1.31 universes.',
    preset: { host: '0.0.0.0', port: 5568, mode: 'receiver', universes: [1], multicast: true },
  },
  {
    id: 'sensor', side: 'in', icon: 'sensor', protocol: 'mqtt', tech: 'MQTT',
    title: 'Sensor or smart device', blurb: 'ESP32 boards, Home Assistant, anything on a broker.',
    preset: { host: 'localhost', port: 1883, topics: ['#'] },
  },
  {
    id: 'web-in', side: 'in', icon: 'globe', protocol: 'websocket', tech: 'WebSocket',
    title: 'Web page or script', blurb: 'A browser page or a script that sends JSON.',
    preset: { mode: 'server', host: '127.0.0.1', port: 8080 },
  },
  {
    id: 'webhook', side: 'in', icon: 'hook', protocol: 'http', tech: 'HTTP',
    title: 'Webhook', blurb: 'A service that posts to a URL, or a curl in a script.',
    preset: { host: '127.0.0.1', port: 3000, basePath: '/api', cors: false },
  },
  {
    id: 'studio-in', side: 'in', icon: 'studio', tech: 'CLASP',
    title: 'Something on the Studio', blurb: 'Apps with a CLASP library, and MQTT or OSC gear the Studio lets in directly.',
  },
  {
    id: 'test', side: 'in', icon: 'wave', tech: 'built in',
    title: 'Test signals', blurb: 'A slow wave, a fast wave and a beat, to try a patch with no gear.',
  },
  {
    id: 'industrial-in', side: 'in', icon: 'factory', tech: 'S7, MELSEC, FINS, Logix, ADS, Modbus, OPC UA, BACnet, Sparkplug B',
    title: 'PLC or industrial gear', blurb: 'Read tags from PLCs, meters, building controllers and SCADA servers.',
    kinds: KINDS,
  },
  {
    id: 'wireless-in', side: 'in', icon: 'mesh', tech: 'Zigbee2MQTT, Z-Wave JS UI, ChirpStack, The Things Stack',
    title: 'Zigbee, Z-Wave or LoRaWAN', blurb: 'Every device on the network, learned with its types and ranges.',
    kinds: WIRELESS_KINDS,
  },

  {
    id: 'lights-net', side: 'out', icon: 'bulb', protocol: 'artnet', tech: 'Art-Net',
    title: 'Lights on the network', blurb: 'Art-Net nodes, LED drivers and fixtures over Ethernet.',
    // Sends only, from any free port: 6454 stays free for a desk input.
    preset: { host: '0.0.0.0', port: 0, outputAddress: '255.255.255.255:6454' },
  },
  {
    id: 'lights-sacn', side: 'out', icon: 'bulb', protocol: 'sacn', tech: 'sACN',
    title: 'Lights on sACN', blurb: 'E1.31 nodes and consoles, multicast by default.',
    preset: { host: '0.0.0.0', port: 5568, mode: 'sender', universes: [1], multicast: true, sourceName: 'CLASP Bridge' },
  },
  {
    id: 'lights-usb', side: 'out', icon: 'plug', protocol: 'dmx', tech: 'DMX',
    title: 'Lights on a USB interface', blurb: 'ENTTEC DMX USB Pro, Open DMX and FTDI dongles.',
    preset: { dmxInterface: 'enttec-pro', universe: 0, refreshRate: 40 },
  },
  {
    id: 'synth', side: 'out', icon: 'synth', protocol: 'midi', tech: 'MIDI',
    title: 'Instrument or music app', blurb: 'Synths, drum machines, Ableton or Logic through a MIDI port.',
  },
  {
    id: 'visuals', side: 'out', icon: 'screen', protocol: 'osc', tech: 'OSC',
    title: 'Visuals or show app', blurb: 'Resolume, TouchDesigner, QLab, Max, anything that takes OSC.',
    preset: { bind: '0.0.0.0', port: 9001, outputAddress: '127.0.0.1:7000' },
  },
  {
    id: 'smart', side: 'out', icon: 'home', protocol: 'mqtt', tech: 'MQTT',
    title: 'Smart device or broker', blurb: 'Plugs, relays, home automation and dashboards on MQTT.',
    preset: { host: 'localhost', port: 1883 },
  },
  {
    id: 'web-out', side: 'out', icon: 'globe', protocol: 'websocket', tech: 'WebSocket',
    title: 'Web page or script', blurb: 'Pages and scripts that listen for JSON.',
    preset: { mode: 'server', host: '127.0.0.1', port: 8081 },
  },
  {
    id: 'studio-out', side: 'out', icon: 'studio', tech: 'CLASP',
    title: 'Something on the Studio', blurb: 'Set an address that apps on this Studio read.',
  },
  {
    id: 'industrial-out', side: 'out', icon: 'factory', tech: 'S7, MELSEC, FINS, Logix, ADS, Modbus, OPC UA, BACnet, Sparkplug B',
    title: 'PLC or industrial gear', blurb: 'Write setpoints, run flags and coils.',
    // Set up to be written: only points made readwrite take values.
    kinds: KINDS.map((k) => ({ ...k, preset: { ...k.preset, writes: true } })),
  },
  {
    id: 'wireless-out', side: 'out', icon: 'mesh', tech: 'Zigbee2MQTT, Z-Wave JS UI, ChirpStack, The Things Stack',
    title: 'Zigbee, Z-Wave or LoRaWAN', blurb: 'Switch and dim lights, set thermostats, send downlinks.',
    kinds: WIRELESS_KINDS.map((k) => ({ ...k, preset: { ...k.preset, writes: true } })),
  },
]

/** The category a connection most likely came from, for its card icon. */
export function categoryOf(c: Pick<Connection, 'protocol' | 'type' | 'mode'>, side: Side): Category | undefined {
  const given = c.protocol || c.type
  // A Modbus device on a serial line is the Modbus kind still.
  const protocol = given === 'modbus-rtu' ? 'modbus' : given
  const matches = CATEGORIES.filter((k) => k.protocol === protocol || k.kinds?.some((x) => x.protocol === protocol))
  return matches.find((k) => k.side === side) ?? matches[0]
}
