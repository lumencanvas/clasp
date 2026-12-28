// What the add picker and the recipes set up: every category can sit on
// one computer with every other, nothing but the show protocols listens
// beyond this computer, and every recipe cable reaches its device.
import { describe, expect, it } from 'vitest'
import { CATEGORIES, categoryOf } from '../../src/lib/catalog'
import { RECIPES } from '../../src/lib/recipes'
import { endpointOn, namespaceFor, receives, sends } from '../../src/lib/patch-model'
import { createRouteEngine } from '../../src/lib/route-engine'
import { artnetAddr, sacnBridgeSpec, webSocketAddr } from '../../electron/ipc/protocols.js'

/** The port a connection listens on, or null when it only sends or dials out. */
function listens(c: any): { kind: string; host: string; port: number } | null {
  const at = (kind: string, addr: string) => {
    const i = addr.lastIndexOf(':')
    return { kind, host: addr.slice(0, i), port: Number(addr.slice(i + 1)) }
  }
  switch (c.type) {
    case 'osc': return at('udp', `${c.bind}:${c.port}`)
    case 'artnet': return at('udp', artnetAddr(c))
    case 'sacn': return c.mode === 'sender' ? null : at('udp', sacnBridgeSpec(c).source_addr)
    case 'websocket': return c.mode === 'server' ? at('tcp', webSocketAddr(c)) : null
    case 'http': return at('tcp', `${c.host}:${c.port}`)
    default: return null
  }
}

const devices = CATEGORIES.filter((k) => k.protocol && !k.later).map((k) => ({
  id: k.id, name: k.title, type: k.protocol!, protocol: k.protocol!, ...k.preset,
  // MIDI picks real ports in its form; stand ins here.
  ...(k.protocol === 'midi' ? (k.side === 'in' ? { inputPort: 'Keys' } : { outputPort: 'Synth' }) : {}),
}))

describe('the add picker', () => {
  it('puts each category on the side it is for', () => {
    for (const d of devices) {
      const k = CATEGORIES.find((c) => c.id === d.id)!
      expect(k.side === 'in' ? sends(d as any) : receives(d as any), d.id).toBe(true)
    }
  })

  it('opens each port once, so any two can run together', () => {
    const open = devices.map(listens).filter((l) => l && l.port !== 0) as { kind: string; port: number }[]
    const ports = open.map((o) => `${o.kind}:${o.port}`)
    expect(new Set(ports).size).toBe(ports.length)
  })

  it('listens beyond this computer only for show protocols', () => {
    for (const d of devices) {
      const host = listens(d)?.host
      if (host && !['osc', 'artnet', 'sacn'].includes(d.type)) expect(['127.0.0.1', 'localhost'], d.id).toContain(host)
    }
  })
})

describe.each(RECIPES.map((r) => [r.id, r] as const))('recipe %s', (_id, recipe) => {
  const pick = (end: typeof recipe.input) => {
    const d = devices.find((x) => x.id === end.category)
    return d ? { ...d, namespace: namespaceFor(d.type as any, d.name, []) } : null
  }
  const from = pick(recipe.input)
  const to = pick(recipe.output)

  it('sets up devices that send and receive', () => {
    expect(to && receives(to as any)).toBe(true)
    if (recipe.input.jacks.length) expect(from && sends(from as any)).toBe(true)
  })

  it('runs every cable to its own device', () => {
    if (!from || !recipe.input.jacks.length) return
    for (const [i, o] of recipe.cables) {
      const source = endpointOn(from as any, 'in', recipe.input.jacks[i].endpoint)
      const target = endpointOn(to as any, 'out', recipe.output.jacks[o].endpoint)
      const route: any = { id: 'r', enabled: true, source, target, transform: { type: 'direct' } }
      const address = source.address!.replace('/**', '/default/ch/0/cc/' + (source.midiNumber ?? 1))
      const signal: any = { protocol: from.type, address, value: 1, bridgeId: from.id,
        midiType: source.midiType, midiChannel: source.midiChannel, midiNumber: source.midiNumber }
      const { outputs, problems } = createRouteEngine().process(signal, [route], [from, to] as any)
      expect(problems).toEqual([])
      expect(outputs.map((x) => x.address)).toEqual([target.address])
      expect(target.address!.startsWith(`${(to as any).namespace}/`)).toBe(true)
    }
  })
})

describe('the industrial categories', () => {
  it('ask what the device is, and put it on the side they are for', () => {
    for (const k of CATEGORIES.filter((c) => c.kinds)) {
      expect(k.later, k.id).toBeUndefined()
      for (const kind of k.kinds!) {
        const d = { id: 'x', type: kind.protocol, protocol: kind.protocol, host: '10.0.0.7', ...kind.preset } as any
        expect(k.side === 'in' ? sends(d) : receives(d), `${k.id} ${kind.protocol}`).toBe(true)
        expect(categoryOf(d, k.side)?.id).toBe(k.id)
      }
    }
    // PLCs and industrial gear; Zigbee, Z-Wave and LoRaWAN.
    expect(CATEGORIES.filter((c) => c.kinds).map((c) => c.side).sort()).toEqual(['in', 'in', 'out', 'out'])
  })

  it('come in read only, unless picked to be written', () => {
    for (const id of ['industrial-in', 'wireless-in']) {
      const into = CATEGORIES.find((c) => c.id === id)!
      for (const kind of into.kinds!) expect(receives({ protocol: kind.protocol, ...kind.preset } as any)).toBe(false)
    }
  })
})
