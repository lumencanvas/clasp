import { beforeEach, describe, expect, it, vi } from 'vitest'
import { presets } from '../../src/presets/index.js'
import { createRouteEngine } from '../../src/lib/route-engine'
import { directionOf, isUnder, namespaceOf, outputTarget } from '../../electron/ipc/connection-io.js'
import { artnetAddr, webSocketAddr } from '../../electron/ipc/protocols.js'

/** The UDP or TCP port a connection listens on, or null. */
function listens(c: any): { kind: string; host: string; port: number } | null {
  const at = (kind: string, addr: string) => {
    const i = addr.lastIndexOf(':')
    return { kind, host: addr.slice(0, i), port: Number(addr.slice(i + 1)) }
  }
  switch (c.type) {
    case 'clasp': return at('tcp', c.address)
    case 'osc': return at('udp', `${c.bind}:${c.port}`)
    case 'artnet': return at('udp', artnetAddr(c))
    case 'websocket': return at('tcp', webSocketAddr(c))
    case 'http': return at('tcp', `${c.host}:${c.port}`)
    default: return null
  }
}

describe.each(presets.map((p: any) => [p.id, p] as const))('preset %s', (_id, preset: any) => {
  const connections = preset.servers.filter((s: any) => s.type !== 'clasp')

  it('opens each port once, and only OSC beyond this computer', () => {
    const open = preset.servers.map(listens).filter(Boolean)
    const ports = open.map((o: any) => `${o.kind}:${o.port}`)
    expect(new Set(ports).size).toBe(ports.length)
    for (const s of preset.servers) {
      const host = listens(s)?.host
      if (host && s.type !== 'osc') expect(['127.0.0.1', 'localhost']).toContain(host)
    }
    expect(preset.bridges).toEqual([]) // a direct link would open a port again
  })

  it('sends to this computer, never to itself or to everyone', () => {
    const udp = connections.map(listens).filter((l: any) => l?.kind === 'udp').map((l: any) => l.port)
    for (const c of connections) {
      const { target, target_addr } = outputTarget(c)
      if (target === 'clasp' || c.type === 'midi') continue
      expect(target_addr).toMatch(/^127\.0\.0\.1:\d+$/)
      expect(udp).not.toContain(Number(target_addr.split(':')[1]))
    }
  })

  it('has routes that reach a connection that sends', () => {
    for (const mapping of preset.mappings) {
      const address = mapping.source.address.replace('/**', '/some/thing')
      const { outputs, problems } = createRouteEngine().process(
        { protocol: mapping.source.protocol, address, value: 1 },
        [{ ...mapping, id: 'm', enabled: true }],
        connections
      )
      expect(problems).toEqual([])
      const target = connections.find((c: any) => c.type === mapping.target.protocol
        && isUnder(namespaceOf(c), outputs[0].address))
      expect(target && directionOf(target).output).toBe(true)
    }
  })
})

describe('applyPreset', () => {
  const started: any[] = []
  beforeEach(() => {
    vi.resetModules()
    started.length = 0
    const stored = new Map<string, string>()
    vi.stubGlobal('localStorage', {
      getItem: (k: string) => stored.get(k) ?? null,
      setItem: (k: string, v: string) => stored.set(k, v),
    })
    vi.stubGlobal('window', { clasp: { startServer: async (c: any) => { started.push(c); return { id: c.id } } } })
  })

  it('starts the router and connections with every field, and adds the routes', async () => {
    const { useOnboarding } = await import('../../src/composables/useOnboarding')
    const { useRoutes } = await import('../../src/composables/useRoutes')
    const onboarding = useOnboarding()
    expect(onboarding.step.value).toBe(0) // the welcome page
    await onboarding.applyPreset('lighting-console')
    expect(started.map((c) => c.type)).toEqual(['clasp', 'osc', 'artnet'])
    expect(started[2]).toMatchObject({ outputAddress: '127.0.0.1:6454', port: 6455 })
    expect(new Set(started.map((c) => c.id)).size).toBe(3)
    expect(useRoutes().routes.value).toHaveLength(4)
    // The router that runs is used again.
    await onboarding.applyPreset('sensor-network')
    expect(started.filter((c) => c.type === 'clasp')).toHaveLength(1)
    const saved = JSON.parse(localStorage.getItem('clasp-bridge-servers')!)
    expect(saved.find((c: any) => c.type === 'artnet').outputAddress).toBe('127.0.0.1:6454')
  })
})
