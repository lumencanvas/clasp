// Direct links were a separate feature up to 4.x: one protocol address to
// another, without a router. They never forwarded anything. A connection
// for each end and a signal route between them do what they promised, so
// saved links and old config files are turned into those.
import type { AnyProtocol, Connection, SignalRoute } from './types'
import { defaultNamespaces, namespaceOf } from './signal-address'

export interface OldDirectLink {
  source: AnyProtocol
  sourceAddr?: string
  target: AnyProtocol
  targetAddr?: string
}

export interface ConvertedLinks {
  connections: Partial<Connection>[]
  routes: SignalRoute[]
  /** What the user still has to do. */
  notes: string[]
}

type Config = Partial<Connection>

const isDmxLike = (p: AnyProtocol) => ['artnet', 'sacn', 'dmx'].includes(p)
const listens = (p: AnyProtocol) => ['osc', 'artnet', 'sacn', 'websocket', 'http'].includes(p)
const sendsToAddress = (p: AnyProtocol) => p === 'osc' || p === 'artnet'

function hostPort(addr = ''): { host?: string; port?: number } {
  const m = addr.match(/^(.*):(\d+)$/)
  if (!m) return addr ? { host: addr } : {}
  return { host: m[1] || undefined, port: Number(m[2]) }
}

/** The form fields that make a connection use `addr`. */
function fieldsFor(protocol: AnyProtocol, addr?: string): Config {
  if (protocol === 'midi') return { inputPort: addr || 'default' }
  if (protocol === 'dmx') return { serialPort: addr }
  const { host, port } = hostPort(addr)
  return protocol === 'osc' ? { bind: host, port } : { host, port }
}

/** Whether `c` already uses the address `fields` names. */
function usesSame(c: Config, protocol: AnyProtocol, fields: Config): boolean {
  if ((c.type || c.protocol) !== protocol) return false
  // Two listeners on one port cannot both run, whatever their host.
  const keys = listens(protocol) ? ['port'] : Object.keys(fields)
  return keys.every((k) => (c as any)[k] === (fields as any)[k])
}

export function convertDirectLinks(
  links: readonly OldDirectLink[],
  existing: readonly Config[],
  idPrefix: string
): ConvertedLinks {
  const out: ConvertedLinks = { connections: [], routes: [], notes: [] }
  const all = () => [...existing, ...out.connections]

  function add(protocol: AnyProtocol, fields: Config): Config {
    const taken = all().filter((c) => (c.type || c.protocol) === protocol)
      .map((c) => namespaceOf(protocol, c.namespace))
    const base = defaultNamespaces[protocol]
    let namespace = base
    for (let n = 2; taken.includes(namespace); n++) namespace = `${base}-${n}`
    const connection: Config = {
      type: protocol as Connection['type'],
      protocol: protocol as Connection['protocol'],
      name: `${protocol.toUpperCase()} (from a direct link)`,
      ...fields,
      ...(namespace !== base ? { namespace } : {}),
    }
    out.connections.push(connection)
    return connection
  }

  function sourceOf(link: OldDirectLink): Config {
    const fields = fieldsFor(link.source, link.sourceAddr)
    return all().find((c) => usesSame(c, link.source, fields)) ?? add(link.source, fields)
  }

  function targetOf(link: OldDirectLink): Config {
    const { target, targetAddr } = link
    const sameType = all().filter((c) => (c.type || c.protocol) === target)
    if (sendsToAddress(target)) {
      const found = sameType.find((c) => c.outputAddress === targetAddr)
      if (found) return found
      // It only sends, so it listens where nothing else does.
      const ports = all().map((c) => c.port)
      let port = target === 'osc' ? 9001 : 6455
      while (ports.includes(port)) port++
      const local = target === 'osc' ? { bind: '127.0.0.1' } : { host: '127.0.0.1' }
      return add(target, { ...local, port, outputAddress: targetAddr })
    }
    if (target === 'midi') {
      const found = sameType.find((c) => c.outputPort === targetAddr)
      return found ?? add(target, { outputPort: targetAddr })
    }
    const fields = fieldsFor(target, targetAddr)
    const found = sameType.find((c) => usesSame(c, target, fields)
      && (target !== 'sacn' || c.mode === 'sender' || c.mode === 'bidirectional'))
    return found ?? add(target, target === 'sacn' ? { mode: 'sender' } : fields)
  }

  links.forEach((link, i) => {
    const { source, target } = link
    const label = `${source} to ${target}`
    if (source === 'dmx') {
      out.notes.push(`The link from ${label} was dropped: DMX only sends`)
      return
    }
    if (source === 'clasp' && target === 'clasp') {
      out.notes.push(`The link from ${label} was dropped: connections use their own router`)
      return
    }
    // One end is the router itself: the connection alone does it.
    const from = source === 'clasp' ? null : sourceOf(link)
    const to = target === 'clasp' ? null : targetOf(link)
    if (target === 'dmx' && !to?.dmxInterface) {
      out.notes.push(`Choose the DMX interface of "${to?.name}"`)
    }
    if (!from || !to || from === to) return

    // A fader address names no DMX channel or MIDI controller.
    const maps = isDmxLike(target) ? isDmxLike(source) : target !== 'midi' || source === 'midi'
    if (!maps) out.notes.push(`Set the target and turn on the route from ${label}`)
    out.routes.push({
      id: `${idPrefix}-${i}`,
      enabled: maps,
      source: { protocol: source, address: `${namespaceOf(source, from.namespace)}/**` },
      target: maps
        ? { protocol: target, address: `${namespaceOf(target, to.namespace)}/**` }
        : { protocol: target },
      transform: { type: 'direct' },
    })
  })
  return out
}
