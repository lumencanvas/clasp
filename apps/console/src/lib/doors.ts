// The ways into the relay, and where a message that comes in by one lands
// in the address space. The mappings follow the router's MQTT and OSC
// doors and the bridges in clasp-bridge.
import type { HostInfo } from './api'
import { hostOf } from './reach'

export type Listener = HostInfo['listeners'][number]

/** How far a bind address reaches, widest first: 3 any network, 2 a network, 1 this machine. */
export function reachOf(address: string): { rank: number; words: string } {
  const h = hostOf(address)
  if (h === '0.0.0.0' || h === '::') return { rank: 3, words: 'Every network this machine is on' }
  if (h === '127.0.0.1' || h === '::1' || h === 'localhost' || h.startsWith('127.')) return { rank: 1, words: 'This machine only' }
  if (/^(10\.|192\.168\.|172\.(1[6-9]|2\d|3[01])\.|169\.254\.|fd|fe80)/i.test(h)) return { rank: 2, words: `The local network, at ${h}` }
  return { rank: 2, words: `Wherever ${h} is reachable` }
}

/** The session transport a listener's clients carry, when it has clients. */
export function transportOf(listenerName: string): string | null {
  const n = listenerName.toLowerCase()
  if (n.startsWith('websocket')) return 'websocket'
  if (n.startsWith('quic')) return 'quic'
  if (n.startsWith('mqtt')) return 'mqtt'
  if (n.startsWith('osc')) return 'osc'
  return null
}

/** Open to anyone who can reach it. */
export function unguarded(l: Listener): boolean {
  return /^nothing/i.test(l.protected_by) && !/status only|counts only|discovery only/i.test(l.protected_by)
}

/** A namespace as the router's doors use it: a leading `/`, no trailing one, empty for none. */
export function prefix(namespace: string): string {
  const t = namespace.replace(/^\/+|\/+$/g, '')
  return t ? `/${t}` : ''
}

/** A way a message comes in, and how its own address becomes a CLASP address. */
export interface Source {
  key: string
  label: string
  /** What to type, such as `an MQTT topic`. */
  asks: string
  example: string
  land: (input: string) => { address: string; note?: string } | { problem: string }
}

export function mqttSource(key: string, label: string, namespace: string, raw = false): Source {
  const ns = raw ? namespace : prefix(namespace)
  return {
    key,
    label,
    asks: 'An MQTT topic',
    example: 'sensors/greenhouse/temp',
    land: (topic) => {
      if (/[+#]/.test(topic)) return { problem: 'A topic with + or # is a filter: give one topic a device publishes to.' }
      return { address: `${ns}/${topic}` }
    },
  }
}

export function oscSource(key: string, label: string, namespace: string, raw = false): Source {
  const ns = raw ? namespace : prefix(namespace)
  return {
    key,
    label,
    asks: 'An OSC address',
    example: '/fader/1',
    land: (path) => (path.startsWith('/') ? { address: `${ns}${path}` } : { problem: 'An OSC address starts with /.' }),
  }
}

/** Art-Net, sACN and DMX: one address per channel of a universe. */
export function channelSource(key: string, label: string, namespace: string): Source {
  return {
    key,
    label,
    asks: 'A universe and channel',
    example: '1/1',
    land: (input) => {
      const m = input.trim().match(/^(\d+)\s*[/ ,.]\s*(\d+)$/)
      if (!m) return { problem: 'Give the universe and the channel, such as 1/1.' }
      const channel = Number(m[2])
      if (channel < 1 || channel > 512) return { problem: 'A channel is 1 to 512.' }
      return { address: `${namespace}/${Number(m[1])}/${channel}`, note: 'Each channel that changes is set on its own, as a level from 0 to 255.' }
    },
  }
}

export const clasp: Source = {
  key: 'clasp',
  label: 'A CLASP client',
  asks: 'A CLASP address',
  example: '/lights/stage/dimmer',
  land: (a) => (a.startsWith('/') ? { address: a } : { problem: 'A CLASP address starts with /.' }),
}
