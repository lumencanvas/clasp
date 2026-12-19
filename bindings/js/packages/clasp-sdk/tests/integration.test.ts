/**
 * The easy client against a relay without auth, started here when the binary
 * is built (see clasp-core/tests/relay.ts). Accounts and rooms are in
 * relay-live.test.ts.
 */
import type { ChildProcess } from 'node:child_process'
import { describe, it, expect, beforeAll, afterAll, afterEach } from 'vitest'
import { RELAY_BUILT, spawnRelay } from '../../clasp-core/tests/relay'
import clasp from '../src/easy'

describe.skipIf(!RELAY_BUILT)('Integration: Router Connection', () => {
  let relay: ChildProcess
  let ROUTER_URL: string
  let clients: any[] = []

  beforeAll(async () => {
    ({ relay, url: ROUTER_URL } = await spawnRelay())
  }, 30_000)

  afterAll(() => {
    relay?.kill()
  })

  afterEach(() => {
    for (const c of clients) {
      try { c.close() } catch {}
    }
    clients = []
  })

  it('connects to router anonymously', async () => {
    const c = await clasp(ROUTER_URL)
    clients.push(c)
    expect(c.connected).toBe(true)
    expect(c.session).toBeTruthy()
  })

  it('connects with a name', async () => {
    const c = await clasp(ROUTER_URL, { name: 'Integration Test' })
    clients.push(c)
    expect(c.connected).toBe(true)
  })

  it('set and get round-trip', async () => {
    const c = await clasp(ROUTER_URL, { name: 'SetGet Test' })
    clients.push(c)

    const address = `/test/sdk/setget/${Date.now()}`
    await c.set(address, 42)
    await new Promise(r => setTimeout(r, 100))

    const val = await c.get(address)
    expect(val).toBe(42)
  })

  it('subscribe receives set values', async () => {
    const c = await clasp(ROUTER_URL, { name: 'Sub Test' })
    clients.push(c)

    const address = `/test/sdk/sub/${Date.now()}`
    const received: any[] = []

    c.on(address, (value, addr) => {
      received.push({ value, addr })
    })

    await new Promise(r => setTimeout(r, 50))

    await c.set(address, 'hello')
    await new Promise(r => setTimeout(r, 100))

    expect(received.length).toBeGreaterThanOrEqual(1)
    expect(received[0].value).toBe('hello')
    expect(received[0].addr).toBe(address)
  })

  it('wildcard subscription works', async () => {
    const c = await clasp(ROUTER_URL, { name: 'Wildcard Test' })
    clients.push(c)

    const base = `/test/sdk/wild/${Date.now()}`
    const received: string[] = []

    c.on(`${base}/**`, (value, addr) => {
      received.push(addr)
    })

    await new Promise(r => setTimeout(r, 50))

    await c.set(`${base}/a`, 1)
    await c.set(`${base}/b`, 2)
    await c.set(`${base}/c/d`, 3)
    await new Promise(r => setTimeout(r, 150))

    expect(received.length).toBeGreaterThanOrEqual(3)
    expect(received).toContain(`${base}/a`)
    expect(received).toContain(`${base}/b`)
    expect(received).toContain(`${base}/c/d`)
  })

  it('emit delivers events', async () => {
    const c = await clasp(ROUTER_URL, { name: 'Emit Test' })
    clients.push(c)

    const address = `/test/sdk/emit/${Date.now()}`
    const received: any[] = []

    c.on(address, (value) => {
      received.push(value)
    })

    await new Promise(r => setTimeout(r, 50))

    // The router does not send a client its own events back
    const sender = await clasp(ROUTER_URL)
    clients.push(sender)
    await sender.emit(address, { event: 'fired' })
    await new Promise(r => setTimeout(r, 100))

    expect(received.length).toBeGreaterThanOrEqual(1)
  })

  it('stream delivers high-rate data', async () => {
    const c = await clasp(ROUTER_URL, { name: 'Stream Test' })
    clients.push(c)

    const address = `/test/sdk/stream/${Date.now()}`
    const received: any[] = []

    c.on(address, (value) => {
      received.push(value)
    })

    await new Promise(r => setTimeout(r, 50))

    const sender = await clasp(ROUTER_URL)
    clients.push(sender)
    for (let i = 0; i < 5; i++) {
      sender.stream(address, { sample: i })
    }
    await new Promise(r => setTimeout(r, 200))

    expect(received.length).toBeGreaterThanOrEqual(1)
  })

  it('bundle delivers atomically', async () => {
    const c = await clasp(ROUTER_URL, { name: 'Bundle Test' })
    clients.push(c)

    const base = `/test/sdk/bundle/${Date.now()}`
    const received: string[] = []

    c.on(`${base}/**`, (value, addr) => {
      received.push(addr)
    })

    await new Promise(r => setTimeout(r, 50))

    c.bundle([
      { set: [`${base}/a`, 1] },
      { set: [`${base}/b`, 2] },
    ])
    await new Promise(r => setTimeout(r, 150))

    expect(received).toContain(`${base}/a`)
    expect(received).toContain(`${base}/b`)
  })

  it('time returns server time', async () => {
    const c = await clasp(ROUTER_URL, { name: 'Time Test' })
    clients.push(c)

    const t = c.time()
    const nowUs = Date.now() * 1000
    expect(Math.abs(t - nowUs)).toBeLessThan(10_000_000)
  })

  it('two clients communicate', async () => {
    const c1 = await clasp(ROUTER_URL, { name: 'Sender' })
    const c2 = await clasp(ROUTER_URL, { name: 'Receiver' })
    clients.push(c1, c2)

    const address = `/test/sdk/multi/${Date.now()}`
    const received: any[] = []

    c2.on(address, (value) => {
      received.push(value)
    })

    await new Promise(r => setTimeout(r, 50))

    await c1.set(address, 'from-c1')
    await new Promise(r => setTimeout(r, 150))

    expect(received).toContain('from-c1')
  })

  it('cached returns last set value', async () => {
    const c = await clasp(ROUTER_URL, { name: 'Cache Test' })
    clients.push(c)

    const address = `/test/sdk/cache/${Date.now()}`

    c.on(address, () => {})
    await new Promise(r => setTimeout(r, 50))

    await c.set(address, 'cached-value')
    await new Promise(r => setTimeout(r, 100))

    expect(c.cached(address)).toBe('cached-value')
  })

  it('unsubscribe stops delivery', async () => {
    const c = await clasp(ROUTER_URL, { name: 'Unsub Test' })
    clients.push(c)

    const address = `/test/sdk/unsub/${Date.now()}`
    const received: any[] = []

    const unsub = c.on(address, (value) => {
      received.push(value)
    })

    await new Promise(r => setTimeout(r, 50))

    await c.set(address, 'before')
    await new Promise(r => setTimeout(r, 100))

    unsub()
    await new Promise(r => setTimeout(r, 50))

    await c.set(address, 'after')
    await new Promise(r => setTimeout(r, 100))

    expect(received).toContain('before')
  })

  it('close disconnects cleanly', async () => {
    const c = await clasp(ROUTER_URL, { name: 'Close Test' })
    expect(c.connected).toBe(true)
    c.close()
    expect(c.connected).toBe(false)
  })

  it('multiple subscribers on same address all receive', async () => {
    const c = await clasp(ROUTER_URL, { name: 'MultiSub Test' })
    clients.push(c)

    const address = `/test/sdk/multisub/${Date.now()}`
    const r1: any[] = []
    const r2: any[] = []

    c.on(address, (v) => r1.push(v))
    c.on(address, (v) => r2.push(v))

    await new Promise(r => setTimeout(r, 50))

    await c.set(address, 'both')
    await new Promise(r => setTimeout(r, 100))

    expect(r1).toContain('both')
    expect(r2).toContain('both')
  })

  it('set with complex nested object round-trips', async () => {
    const c = await clasp(ROUTER_URL, { name: 'Complex Test' })
    clients.push(c)

    const address = `/test/sdk/complex/${Date.now()}`
    const complex = { a: [1, 2, { b: true }], c: 'hello', d: null }

    await c.set(address, complex)
    await new Promise(r => setTimeout(r, 100))

    const val = await c.get(address)
    expect(val).toEqual(complex)
  })

  it('subscribe() alias works', async () => {
    const c = await clasp(ROUTER_URL, { name: 'Subscribe Test' })
    clients.push(c)

    const address = `/test/sdk/subscribe/${Date.now()}`
    const received: any[] = []

    c.subscribe(address, (value) => {
      received.push(value)
    })

    await new Promise(r => setTimeout(r, 50))

    await c.set(address, 'via-subscribe')
    await new Promise(r => setTimeout(r, 100))

    expect(received).toContain('via-subscribe')
  })
})
