/** Connections and the router they were given: never another one. */
import { createRequire } from 'node:module'
import { afterAll, beforeAll, describe, expect, it, vi } from 'vitest'
import { binaries, oscFloat, settle, startApp, startRouter, udp, until } from './harness'

const require = createRequire(import.meta.url)
const LOCAL = 7604
const REMOTE = 7605
const OSC_IN = 7606
const HTTP = 7607
const REFUSING = 7608
const TOKEN = 'cpsk_abcdefghijklmnopqrstuvwxyz012345'
const WRONG = 'cpsk_wrongwrongwrongwrongwrongwrong00'

describe.skipIf(!binaries)('the router a connection was given', () => {
  let app: Awaited<ReturnType<typeof startApp>>
  let sender: Awaited<ReturnType<typeof udp>>
  let stopRemote: () => Promise<void>
  const clients: any[] = []
  const logged: string[] = []

  const client = async (port: number, token?: string) => {
    const { Clasp } = require('@clasp-to/core')
    const c = new Clasp(`ws://127.0.0.1:${port}`, { token, reconnect: false })
    await c.connect()
    const seen: string[] = []
    c.on('/**', (_: any, address: string) => seen.push(address))
    clients.push(c)
    return seen
  }
  const connection = (id: string) => app.connections.connections.value.find((c) => c.id === id)!

  beforeAll(async () => {
    for (const method of ['log', 'info', 'warn', 'error'] as const) {
      vi.spyOn(console, method).mockImplementation((...args) => void logged.push(args.map(String).join(' ')))
    }
    app = await startApp()
    sender = await udp()
    stopRemote = await startRouter(REMOTE, TOKEN)
    // The local router is first, where connections used to fall back to.
    await app.routers.add({ id: 'local', name: 'Local', address: `127.0.0.1:${LOCAL}` })
    expect(await app.routers.add({
      id: 'remote', name: 'Stage', address: `127.0.0.1:${REMOTE}`, isRemote: true, token: TOKEN,
    })).toBe(true)
    await app.connect({
      id: 'osc', type: 'osc', protocol: 'osc', name: 'OSC', bind: '127.0.0.1', port: OSC_IN, routerId: 'remote',
    })
  }, 20000)

  afterAll(async () => {
    clients.forEach((c) => c.close())
    sender?.close()
    await app?.stop()
    await stopRemote?.()
    vi.restoreAllMocks()
  }, 10000)

  it('is the remote one, with its token', async () => {
    const onLocal = await client(LOCAL)
    const onRemote = await client(REMOTE, TOKEN)
    sender.send(oscFloat('/fader', 0.5), OSC_IN)
    await until(() => onRemote.includes('/osc/fader'), 'the value on the remote router')
    await settle()
    expect(onLocal).not.toContain('/osc/fader')
  })

  it('checks health without asking a UDP port over TCP', async () => {
    const osc = await app.call('health-check', 'osc')
    expect(osc.checks).toMatchObject({ processRunning: true, portOpen: null, routerConnected: true })
    expect(osc.healthy).toBe(true)
    await app.connect({
      id: 'http', type: 'http', protocol: 'http', name: 'HTTP', host: '127.0.0.1', port: HTTP, routerId: 'local',
    })
    expect((await app.call('health-check', 'http')).checks.portOpen).toBe(true)
    expect(await app.call('health-check', 'local')).toMatchObject({ healthy: true, checks: { portOpen: true } })
    expect(await app.call('health-check', 'remote')).toMatchObject({ healthy: true, checks: { portOpen: null } })
  })

  it('stays the one given while it is down, and is used again once it is back', async () => {
    await stopRemote()
    await until(() => connection('osc').routerError, 'the connection to say so')
    // Its own socket and the app's monitor close one after the other.
    await until(() => app.routers.routers.value.find((r) => r.id === 'remote')!.status === 'error', 'the router to show it')
    expect((await app.call('health-check', 'osc')).healthy).toBe(false)
    // A new one for it starts, and waits instead of using the local router.
    expect(await app.connections.add({
      id: 'late', type: 'osc', protocol: 'osc', name: 'Late', bind: '127.0.0.1', port: 7609, routerId: 'remote',
    })).toBe(true)
    expect(connection('late').routerError).toMatch(/"Stage" is not available/)
    await settle()
    expect(app.state.bridgeRouterConnections.size).toBe(1) // http, on the local one

    stopRemote = await startRouter(REMOTE, TOKEN)
    await until(() => connection('osc').routerConnected && connection('late').routerConnected, 'both back', 12000)
    expect(app.state.bridgeRouterConnections.get('late').routerId).toBe('remote')
    expect(connection('late').routerError).toBeUndefined()
  }, 20000)

  it('is never guessed: an unknown or missing one is an error', async () => {
    for (const routerId of ['gone', undefined]) {
      const before = app.sent.length
      await app.call('start-server', {
        id: 'stray', type: 'osc', name: 'Stray', bind: '127.0.0.1', port: 7609 + 8, routerId,
      })
      const status = app.sent.slice(before).find((s) => s.channel === 'bridge-router-status')
      expect(status?.data).toMatchObject({ bridgeId: 'stray', connected: false, error: expect.any(String) })
      await settle(100)
      expect(app.state.bridgeRouterConnections.has('stray')).toBe(false)
    }
    await app.call('stop-server', 'stray')
  })

  it('says when a remote router refuses the token, and logs no token', async () => {
    const stop = await startRouter(REFUSING, TOKEN)
    expect(await app.routers.add({
      id: 'refusing', name: 'Refusing', address: `127.0.0.1:${REFUSING}`, isRemote: true, token: WRONG,
    })).toBe(false)
    expect(app.routers.routers.value.find((r) => r.id === 'refusing')!.error).toMatch(/did not take the code/)
    await app.routers.remove('refusing')
    await stop()
    expect(logged.length).toBeGreaterThan(0)
    expect(logged.join('\n')).not.toMatch(/cpsk_/)
  })
})
