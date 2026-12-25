// What to set on the other side so a device and the Bridge find each other:
// the address to type into TouchOSC, the URL a script calls, the broker the
// Bridge uses. Plain words, from the device's settings and this computer's
// network addresses.

import type { Side } from './patch-model'

export interface ReachLine {
  label: string
  value: string
  /** Holds a token: shown masked, copied whole. */
  secret?: boolean
}

export interface Reach {
  /** One sentence: what to do on the other side. */
  say: string
  /** Values to type there, each with a copy button. */
  lines: ReachLine[]
  /** A caution, when the settings get in the way. */
  warn?: string
}

/** Address as `host:port`; an IPv6 host gets brackets. */
function hp(host: string, port: number | string) {
  return host.includes(':') ? `[${host}]:${port}` : `${host}:${port}`
}

function localOnly(host?: string) {
  const h = (host ?? '').trim()
  return h === '127.0.0.1' || h === 'localhost' || h === '::1'
}

/** The addresses other computers can use, or this computer's own. */
function hosts(bind: string | undefined, lan: string[]) {
  if (localOnly(bind)) return ['127.0.0.1']
  const b = (bind ?? '').trim()
  if (b && b !== '0.0.0.0' && b !== '::') return [b]
  return lan.length ? lan : ['127.0.0.1']
}

const ONLY_HERE = 'Only apps on this computer can reach it now. To let other computers in, set it to listen on all networks (0.0.0.0).'

export function reachOf(protocol: string, side: Side, c: Record<string, any>, lan: string[]): Reach | null {
  switch (protocol) {
    case 'osc': {
      if (side === 'out') {
        const to = String(c.outputAddress || '')
        if (!to) return { say: 'Give it an address to send to: the computer and port the receiving app listens on.', lines: [] }
        return { say: 'Set the receiving app to take OSC on this port.', lines: [{ label: 'Sends to', value: to }] }
      }
      const port = c.port ?? 9000
      const at = hosts(c.bind, lan)
      return {
        say: 'In the app or tablet, set OSC to send to this computer:',
        lines: [...at.map((h, i) => ({ label: at.length > 1 ? `Host ${i + 1}` : 'Host', value: h })), { label: 'Port', value: String(port) }],
        warn: localOnly(c.bind) ? ONLY_HERE : undefined,
      }
    }
    case 'artnet': {
      if (side === 'out') {
        const to = String(c.outputAddress || '255.255.255.255:6454')
        return {
          say: to.startsWith('255.') ? 'It sends Art-Net to everything on this network.' : 'It sends Art-Net to this address.',
          lines: [{ label: 'Sends to', value: to }, { label: 'Universe', value: String(c.universe ?? 0) }],
        }
      }
      const at = hosts(c.host, lan)
      return {
        say: 'Set the desk to send Art-Net to this computer, or to the whole network:',
        lines: [...at.map((h) => ({ label: 'Host', value: h })), { label: 'Port', value: String(c.port || 6454) }],
        warn: localOnly(c.host) ? ONLY_HERE : undefined,
      }
    }
    case 'sacn': {
      const u = Array.isArray(c.universes) && c.universes.length ? c.universes.join(', ') : '1'
      return side === 'out'
        ? { say: c.multicast === false ? 'It sends sACN to the listed computers.' : 'It sends sACN on this network; receivers patch these universes.', lines: [{ label: 'Universes', value: u }] }
        : { say: 'Set the desk to send sACN (E1.31) on this network, on these universes:', lines: [{ label: 'Universes', value: u }] }
    }
    case 'mqtt': {
      const broker = hp(String(c.host || 'localhost'), c.port ?? 1883)
      const topics = Array.isArray(c.topics) && c.topics.length ? c.topics.join(', ') : '#'
      return side === 'out'
        ? { say: 'It publishes to topics on this broker; devices subscribe to them.', lines: [{ label: 'Broker', value: broker }] }
        : {
            say: 'Devices publish to the broker; the Bridge listens on these topics.',
            lines: [{ label: 'Broker', value: broker }, { label: 'Topics', value: topics }],
            warn: localOnly(c.host) ? 'The broker has to run on this computer. Put its address here if it runs elsewhere, such as on Home Assistant.' : undefined,
          }
    }
    case 'websocket': {
      if (c.mode === 'client') {
        return { say: 'It connects to this WebSocket server and sends or reads JSON messages.', lines: [{ label: 'Server', value: String(c.host || c.address || '') }] }
      }
      const port = c.port ?? 8080
      const at = hosts(c.host, lan)
      return {
        say:
          side === 'out'
            ? 'Pages and scripts connect here and receive JSON like {"address": "/fader", "value": 0.5}.'
            : 'Connect a page or script here and send JSON like {"address": "/fader", "value": 0.5}.',
        lines: at.map((h) => ({ label: 'URL', value: `ws://${hp(h, port)}` })),
        warn: localOnly(c.host) ? ONLY_HERE : undefined,
      }
    }
    case 'http': {
      if (c.mode === 'client') return { say: 'It calls this server.', lines: [{ label: 'Server', value: String(c.url || c.host || '') }] }
      const base = String(c.basePath ?? '/api').replace(/\/$/, '')
      const at = hosts(c.host, lan)
      const token = String(c.authToken || '')
      return {
        say: 'Send a PUT with a JSON body such as {"value": 0.5} to set a value; a POST is a one-off event. Any name after the path becomes a control.',
        lines: [
          ...at.map((h) => ({ label: 'URL', value: `http://${hp(h, c.port ?? 3000)}${base}/your-name` })),
          ...(token ? [{ label: 'Header', value: `Authorization: Bearer ${token}`, secret: true }] : []),
        ],
        warn: localOnly(c.host) ? ONLY_HERE : !token ? 'Other computers can reach it, so it needs a token: it will not start without one.' : undefined,
      }
    }
    case 'midi':
      return { say: 'Plug the device in, then pick its port here. Every message on it shows up.', lines: [] }
    case 'dmx':
      return { say: 'Plug the DMX interface in and pick it here.', lines: [] }
    default:
      return null
  }
}
