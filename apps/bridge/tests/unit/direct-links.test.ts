import { beforeEach, describe, expect, it, vi } from 'vitest'
import { exportConfig, importConfig } from '../../src/lib/config-io.js'
import { convertDirectLinks } from '../../src/lib/direct-links'
import { createRouteEngine } from '../../src/lib/route-engine'
import { outputTarget } from '../../electron/ipc/connection-io.js'

const link = (source: any, sourceAddr: string, target: any, targetAddr: string) =>
  ({ source, sourceAddr, target, targetAddr })

describe('convertDirectLinks', () => {
  it('makes a link from OSC to OSC two connections and a route that carries', () => {
    const { connections, routes } = convertDirectLinks([link('osc', '0.0.0.0:9000', 'osc', '10.0.0.2:8000')], [], 'l')
    expect(connections).toMatchObject([
      { type: 'osc', bind: '0.0.0.0', port: 9000 },
      { type: 'osc', port: 9001, outputAddress: '10.0.0.2:8000', namespace: '/osc-2' },
    ])
    expect(outputTarget(connections[1])).toEqual({ target: 'osc', target_addr: '10.0.0.2:8000' })
    const { outputs, problems } = createRouteEngine()
      .process({ protocol: 'osc', address: '/osc/fader', value: 0.5 }, routes, connections as any)
    expect(problems).toEqual([])
    expect(outputs).toMatchObject([{ protocol: 'osc', address: '/osc-2/fader', value: 0.5 }])
  })

  it('uses the connections there are, and needs no route to the router itself', () => {
    const existing = [{ type: 'osc', protocol: 'osc', bind: '0.0.0.0', port: 9000 }] as any
    const { connections, routes } = convertDirectLinks([
      link('osc', '127.0.0.1:9000', 'clasp', 'localhost:7330'),
      link('mqtt', 'broker:1883', 'websocket', '0.0.0.0:8080'),
      link('mqtt', 'broker:1883', 'clasp', 'x'),
    ], existing, 'l')
    expect(connections.map((c) => c.type)).toEqual(['mqtt', 'websocket'])
    expect(routes).toMatchObject([{ enabled: true, source: { address: '/mqtt/**' }, target: { address: '/ws/**' } }])
  })

  it('leaves a route off when the link never said which channel', () => {
    const { routes, notes } = convertDirectLinks([link('osc', '0.0.0.0:9000', 'artnet', '10.0.0.5:6454')], [], 'l')
    expect(routes).toMatchObject([{ enabled: false, target: { protocol: 'artnet' } }])
    expect(notes.join()).toMatch(/turn on the route from osc to artnet/)
  })
})

describe('config files', () => {
  const file = {
    version: 1,
    servers: [{ type: 'osc', bind: '0.0.0.0', port: 9000 }],
    bridges: [link('osc', '0.0.0.0:9000', 'mqtt', 'broker:1883')],
    mappings: [],
  }

  it('from 4.x import with their links as routes', () => {
    const config = importConfig(file)
    expect(config.servers).toMatchObject([{ type: 'osc' }, { type: 'mqtt', host: 'broker', port: 1883 }])
    expect(config.mappings).toMatchObject([{ source: { address: '/osc/**' }, target: { address: '/mqtt/**' } }])
    expect(new Set(config.servers.map((s: any) => s.id)).size).toBe(2)
    expect(importConfig({ version: 1, servers: [], mappings: [] }).mappings).toEqual([])
  })

  it('import again after an export', () => {
    const { servers, mappings } = importConfig(file)
    const again = importConfig(JSON.parse(JSON.stringify(exportConfig({ servers, mappings }))))
    expect(again.servers).toHaveLength(2)
    expect(again.mappings).toHaveLength(1)
  })
})

describe('links 4.x saved in the app', () => {
  const started: any[] = []
  const stored = new Map<string, string>()
  beforeEach(() => {
    vi.resetModules()
    started.length = 0
    stored.clear()
    stored.set('clasp-bridge-bridges', JSON.stringify([link('osc', '0.0.0.0:9000', 'mqtt', 'broker:1883')]))
    vi.stubGlobal('localStorage', {
      getItem: (k: string) => stored.get(k) ?? null,
      setItem: (k: string, v: string) => stored.set(k, v),
    })
    vi.stubGlobal('window', { clasp: { startServer: async (c: any) => { started.push(c); return { id: c.id } } } })
  })

  it('wait for a router, then are converted once', async () => {
    const { convertSavedLinks } = await import('../../src/composables/useDirectLinks')
    const { useRouters } = await import('../../src/composables/useRouters')
    const { useRoutes } = await import('../../src/composables/useRoutes')
    await convertSavedLinks()
    expect(JSON.parse(stored.get('clasp-bridge-bridges')!)).toHaveLength(1)

    await useRouters().add({ id: 'r', name: 'R', address: 'localhost:7330' })
    await convertSavedLinks()
    await convertSavedLinks()
    expect(started.map((c) => [c.type, c.routerId])).toEqual([['clasp', undefined], ['osc', 'r'], ['mqtt', 'r']])
    expect(useRoutes().routes.value).toHaveLength(1)
    expect(JSON.parse(stored.get('clasp-bridge-mappings')!)).toHaveLength(1)
    expect(JSON.parse(stored.get('clasp-bridge-bridges')!)).toEqual([])
  })

  it('a connection with no router chosen is not given one of several', async () => {
    const { useRouters } = await import('../../src/composables/useRouters')
    const { useConnections } = await import('../../src/composables/useConnections')
    await useRouters().add({ id: 'a', name: 'A', address: 'localhost:1' })
    await useRouters().add({ id: 'b', name: 'B', address: 'localhost:2' })
    const { add, connections } = useConnections()
    expect(await add({ type: 'osc', protocol: 'osc', name: 'O' })).toBe(false)
    expect(await add({ type: 'osc', protocol: 'osc', name: 'O', routerId: 'gone' })).toBe(false)
    expect(started.filter((c) => c.type === 'osc')).toEqual([])
    expect(await add({ type: 'osc', protocol: 'osc', name: 'O', routerId: 'b' })).toBe(true)
    expect(connections.value).toMatchObject([{ routerId: 'b' }])
  })
})
