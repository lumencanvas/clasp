// createRelay({ port: 0 }) runs on a free port and reports it.

import { mkdtempSync } from 'fs'
import { createServer } from 'net'
import { tmpdir } from 'os'
import { join } from 'path'
import { afterEach, describe, expect, it } from 'vitest'
import { createRelay, resolveBinary, type RelayServer } from '../src/index'
import { assignFreePorts } from '../src/ports'

const RELAY_BIN = (() => {
  const target = join(__dirname, '..', '..', '..', '..', '..', 'deploy', 'relay', 'target')
  for (const find of [() => resolveBinary(), () => resolveBinary(join(target, 'debug', 'clasp-relay'))]) {
    try { return find() } catch { /* try next */ }
  }
  return null
})()

describe('assignFreePorts', () => {
  it('replaces only zeros, each with a port of its own that is free', async () => {
    const config = await assignFreePorts({ port: 0, authPort: 0, healthPort: 7360, name: 'x' })
    expect(config).toMatchObject({ healthPort: 7360, name: 'x' })
    expect(config.port).toBeGreaterThan(0)
    expect(config.authPort).not.toBe(config.port)
    const server = createServer()
    await new Promise<void>((resolve, reject) => {
      server.once('error', reject)
      server.listen(config.port, resolve)
    })
    server.close()
  })

  it('leaves a config without zeros alone', async () => {
    expect(await assignFreePorts({ port: 7330 })).toEqual({ port: 7330 })
    expect(await assignFreePorts({})).toEqual({})
  })
})

describe.skipIf(!RELAY_BIN)('createRelay', () => {
  const running: RelayServer[] = []
  const options = { binary: RELAY_BIN!, cwd: mkdtempSync(join(tmpdir(), 'clasp-relay-')), readyTimeout: 15_000 }
  afterEach(async () => {
    await Promise.all(running.splice(0).map((relay) => relay.stop()))
  })

  it('runs two relays at once on port 0', async () => {
    running.push(await createRelay({ port: 0, drainTimeout: 1 }, options))
    running.push(await createRelay((r) => r.port(0).healthPort(0).drainTimeout(1), options))
    const [a, b] = running
    expect(a.url).not.toBe(b.url)
    expect(a.url).not.toMatch(/:(0|7330)$/)
    expect((await fetch(`${b.healthUrl}/healthz`)).ok).toBe(true)
  })

  it('an auth port starts with guest and register off, and fails with the reason otherwise', async () => {
    const auth = await createRelay((r) => r.port(0).authPort(0).noGuest().noRegister().drainTimeout(1), options)
    running.push(auth)
    expect(auth.authUrl).not.toBeNull()
    await expect(createRelay({ port: 0, authPort: 0 }, options)).rejects.toThrow('--app-config')
  })
})
