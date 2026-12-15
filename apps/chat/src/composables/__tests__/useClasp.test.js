import { describe, it, expect, vi, beforeEach } from 'vitest'

// A fake client per connect(), so a test can fire its callbacks.
const clients = []
class FakeClient {
  constructor() {
    this.session = `s${clients.length + 1}`
    this.cb = { connect: [], disconnect: [], reconnect: [], error: [] }
    this.closed = false
    clients.push(this)
  }
  onConnect(f) { this.cb.connect.push(f) }
  onDisconnect(f) { this.cb.disconnect.push(f) }
  onReconnect(f) { this.cb.reconnect.push(f) }
  onError(f) { this.cb.error.push(f) }
  fire(name, arg) { this.cb[name].forEach(f => f(arg)) }
  close() { this.closed = true }
}

vi.mock('@clasp-to/core', () => ({
  ClaspBuilder: class {
    name() { return this }
    features() { return this }
    reconnect() { return this }
    token() { return this }
    async connect() { return new FakeClient() }
  },
}))

describe('useClasp', () => {
  beforeEach(() => {
    clients.length = 0
    vi.resetModules()
  })

  it('counts a reconnect attempt as connected only once it gets in', async () => {
    const { useClasp } = await import('../useClasp.js')
    const clasp = useClasp()
    await clasp.connect('alice')
    const c = clients[0]
    c.fire('disconnect')
    expect(clasp.connected.value).toBe(false)
    c.fire('reconnect', 1)
    expect(clasp.connected.value).toBe(false)
    c.fire('connect')
    expect(clasp.connected.value).toBe(true)
  })

  it('closes the old client on a new connect and ignores it after', async () => {
    const { useClasp } = await import('../useClasp.js')
    const clasp = useClasp()
    await clasp.connect('alice')
    const old = clients[0]
    old.fire('disconnect')
    await clasp.connect('alice')
    expect(old.closed).toBe(true)
    expect(clasp.connected.value).toBe(true)

    // The old client still retrying must not disconnect the new session.
    old.fire('reconnect', 3)
    old.fire('disconnect')
    old.fire('error', new Error('CLASP error 300: Invalid token'))
    expect(clasp.connected.value).toBe(true)
    expect(clasp.error.value).toBe(null)
    expect(clasp.sessionId.value).toBe('s2')
  })
})
