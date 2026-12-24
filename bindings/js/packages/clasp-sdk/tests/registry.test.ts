// RegistryClient's requests, against the shapes in deploy/relay/src/registry.rs.

import { afterEach, describe, expect, it, vi } from 'vitest'
import { RegistryClient } from '../src/registry'

function answer(status: number, body?: unknown) {
  const fetch = vi.fn(
    async (_url: string, _init: RequestInit) => new Response(body === undefined ? null : JSON.stringify(body), { status }),
  )
  vi.stubGlobal('fetch', fetch)
  return fetch
}

const registry = new RegistryClient({ url: 'http://127.0.0.1:7370/', token: 'cpsk_admin' })
afterEach(() => vi.unstubAllGlobals())

describe('RegistryClient', () => {
  it('create() sends the entity type and the key in hex', async () => {
    const fetch = answer(201, { id: 'clasp:x' })
    await registry.create({ name: 'Lamp', publicKey: new Uint8Array(32).fill(10), scopes: ['read:/**'] })
    expect(JSON.parse(fetch.mock.calls[0][1].body as string)).toEqual({
      name: 'Lamp',
      entity_type: 'device',
      public_key: '0a'.repeat(32),
      scopes: ['read:/**'],
    })
  })

  it('updateStatus() and delete() take the empty answers the relay gives', async () => {
    answer(200)
    await expect(registry.updateStatus('clasp:x', 'revoked')).resolves.toBeUndefined()
    answer(204)
    await expect(registry.delete('clasp:x')).resolves.toBeUndefined()
  })

  it('list() passes its page', async () => {
    const fetch = answer(200, [])
    await registry.list({ offset: 100, limit: 50 })
    expect(fetch.mock.calls[0][0]).toBe('http://127.0.0.1:7370/api/entities?offset=100&limit=50')
  })

  it('reports a refusal', async () => {
    answer(403, { error: 'admin scope required' })
    await expect(registry.list()).rejects.toThrow('403')
  })
})
