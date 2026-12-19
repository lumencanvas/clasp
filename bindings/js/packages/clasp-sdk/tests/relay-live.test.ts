// The SDK's HTTP clients and rooms against the relay binary, when it is built
// (see clasp-core/tests/relay.ts; CLASP_RELAY_BIN names another one).

import { generateKeyPairSync } from 'node:crypto'
import { mkdtempSync, readFileSync, writeFileSync } from 'node:fs'
import { createServer } from 'node:net'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import type { ChildProcess } from 'node:child_process'
import { afterAll, beforeAll, describe, expect, it } from 'vitest'
import { RELAY_BUILT, spawnRelay, until } from '../../clasp-core/tests/relay'
import clasp, { JournalClient, RegistryClient, toEntityId, type EasyClient } from '../src/index'

// Set for a relay built with the registry and journal features; a default
// build refuses their flags.
const RELAY_FULL = !!process.env.CLASP_RELAY_FULL

function freePort(): Promise<number> {
  return new Promise((done) => {
    const server = createServer()
    server.listen(0, '127.0.0.1', () => {
      const { port } = server.address() as { port: number }
      server.close(() => done(port))
    })
  })
}

describe.skipIf(!RELAY_BUILT)('against a relay with auth', () => {
  let relay: ChildProcess
  let url: string
  let authUrl: string
  let admin: { url: string; token: string }
  const open: EasyClient[] = []

  beforeAll(async () => {
    const dir = mkdtempSync(join(tmpdir(), 'clasp-sdk-'))
    const config = join(dir, 'app.json')
    const tokenFile = join(dir, 'admin.token')
    writeFileSync(config, JSON.stringify({ scopes: ['read:/**', 'write:/app/**'] }))
    const [authPort, adminPort] = [await freePort(), await freePort()]
    const started = await spawnRelay([
      '--auth-port', String(authPort),
      '--admin-port', String(adminPort),
      '--app-config', config,
      '--admin-token', tokenFile,
      ...(RELAY_FULL ? ['--registry-db', join(dir, 'registry.db'), '--journal-memory'] : []),
    ])
    relay = started.relay
    url = started.url
    authUrl = `http://127.0.0.1:${authPort}`
    admin = { url: `http://127.0.0.1:${adminPort}`, token: readFileSync(tokenFile, 'utf8').trim() }
  }, 30_000)

  afterAll(() => {
    for (const c of open) c.close()
    relay?.kill()
  })

  // The auth endpoints need no session, so the client here is only a holder of URLs.
  async function accounts(): Promise<EasyClient> {
    const { EasyClient } = await import('../src/easy')
    return new EasyClient({ session: null, close() {} } as any, url, { authUrl })
  }

  it('registers, logs in, connects and logs out', async () => {
    const auth = await accounts()
    const created = await auth.register({ username: 'lamp', password: 'correct horse' })
    expect(created.name).toBe('lamp')
    expect(created.scopes).toBeUndefined()
    const again = await auth.login({ username: 'lamp', password: 'correct horse' })
    expect(again.id).toBe(created.id)
    const c = await again.connect()
    open.push(c)
    await c.set('/app/lamp', 1)
    expect(await c.get('/app/lamp')).toBe(1)
    await created.logout()
    await expect(created.logout()).rejects.toThrow('Logout failed (401)')
  })

  it('a guest keeps its id with its secret', async () => {
    const auth = await accounts()
    const guest = await auth.guest({ name: 'Ann' })
    const same = await auth.guest({ name: 'Ann', userId: guest.id, guestSecret: guest.guestSecret })
    expect(same.id).toBe(guest.id)
    await expect(auth.guest({ userId: guest.id })).rejects.toThrow('(409)')
  })

  it.skipIf(!RELAY_FULL)('RegistryClient creates, lists, suspends and deletes an entity', async () => {
    const registry = new RegistryClient(admin)
    const { publicKey } = generateKeyPairSync('ed25519')
    const key = Uint8Array.from(Buffer.from(publicKey.export({ format: 'jwk' }).x!, 'base64url'))
    const entity = await registry.create({ name: 'Lamp', publicKey: key, scopes: ['write:/app/lamp'] })
    expect(entity).toMatchObject({ id: toEntityId(key), entity_type: 'device', scopes: ['write:/app/lamp'] })
    await registry.updateStatus(entity.id, 'suspended')
    expect((await registry.get(entity.id)).status).toBe('suspended')
    expect((await registry.list({ limit: 10 })).map((e) => e.id)).toEqual([entity.id])
    await registry.delete(entity.id)
    expect(await registry.list()).toEqual([])
  })

  it.skipIf(!RELAY_FULL)('JournalClient reads the journal', async () => {
    expect(await new JournalClient(admin).latestSeq()).toBeGreaterThanOrEqual(0)
  })

  it('members of a room read each other; others see envelopes', async () => {
    const auth = await accounts()
    const join = async () => {
      const c = await (await auth.guest()).connect()
      open.push(c)
      return c
    }
    const [a, b, outsider] = [await join(), await join(), await join()]
    const seen: unknown[] = []
    const wire: unknown[] = []
    outsider.on('/app/room/msg', (value) => wire.push(value))
    const roomA = await a.room('/app/room', { password: 'a long shared secret' })
    const roomB = await b.room('/app/room', { password: 'a long shared secret' })
    roomB.on('/app/room/msg', (value) => seen.push(value))
    // The key settles between the two within a moment.
    for (let n = 0; n < 50 && !seen.includes('hello'); n++) {
      await roomA.set('/app/room/msg', 'hello')
      await until(() => seen.includes('hello'), 100)
    }
    expect(seen).toContain('hello')
    expect(wire.length).toBeGreaterThan(0)
    expect(JSON.stringify(wire)).not.toContain('hello')
  })
})
