import { createRequire } from 'node:module'
import { describe, expect, it } from 'vitest'

const require = createRequire(import.meta.url)
const { client, baseUrl, gqlString, PATCH_SDL } = require('../../electron/ipc/defra.js')

/** A stand-in for a DefraDB node: records calls, answers as a node does. */
function node(answers: { collections?: [number, string]; data?: any; errors?: string[] } = {}) {
  const calls: { url: string; body: string; type: string }[] = []
  const fetchImpl = async (url: string, init: any) => {
    calls.push({ url, body: init.body, type: init.headers['Content-Type'] })
    if (url.endsWith('/api/v0/collections')) {
      const [status, text] = answers.collections ?? [200, '[]']
      return { ok: status < 300, status, text: async () => text }
    }
    return { ok: true, status: 200, json: async () => (answers.errors ? { errors: answers.errors.map((message) => ({ message })) } : { data: answers.data ?? {} }) }
  }
  return { calls, fetchImpl }
}

describe('DefraDB snapshots', () => {
  it('checks a node the way clasp-config-defra does', async () => {
    const n = node({ data: { __schema: { queryType: { name: 'Query' } } } })
    expect(await client('http://localhost:9181/', n.fetchImpl).status()).toEqual({ ok: true })
    expect(n.calls[0]).toMatchObject({ url: 'http://localhost:9181/api/v0/graphql', type: 'application/json' })
    expect(JSON.parse(n.calls[0].body)).toEqual({ query: '{ __schema { queryType { name } } }' })
  })

  it('says in words when nothing answers', async () => {
    const refused = async () => { throw new TypeError('fetch failed') }
    expect(await client('http://localhost:9199', refused as any).status()).toEqual({
      ok: false,
      error: 'Nothing answers at http://localhost:9199: check the address, and that the node is running',
    })
  })

  it('makes the collection, taking one that is there already, then saves', async () => {
    const n = node({ collections: [400, 'collection already exists'], data: { add_ClaspBridgePatch: [{ _docID: 'bae-1' }] } })
    const patch = JSON.stringify({ devices: [{ name: 'Desk "A"\nleft' }] })
    const out = await client('http://n:9181', n.fetchImpl).save({ patchId: 'p1', name: 'Show', note: '', patch, rules: '[]', access: '{}', owner: 'me', createdAt: 5 })
    expect(out).toEqual({ docId: 'bae-1' })
    expect(n.calls[0]).toMatchObject({ url: 'http://n:9181/api/v0/collections', type: 'text/plain', body: PATCH_SDL })
    const query = JSON.parse(n.calls[1].body).query as string
    // The patch goes in as one string literal that reads back as the same JSON.
    expect(query).toContain(`patch: ${gqlString(patch)}`)
    expect(JSON.parse(JSON.parse(gqlString(patch)))).toEqual(JSON.parse(patch))
  })

  it('says why a node refused', async () => {
    const n = node({ collections: [500, 'disk full'] })
    await expect(client('http://n', n.fetchImpl).list()).rejects.toThrow(/disk full/)
    const m = node({ errors: ['no such field'] })
    await expect(client('http://n', m.fetchImpl).get('x')).rejects.toThrow(/no such field/)
  })

  it('takes only http and https nodes', () => {
    expect(baseUrl('https://defra.example/sub/')).toBe('https://defra.example/sub')
    expect(() => baseUrl('file:///etc/passwd')).toThrow(/http/)
    expect(() => baseUrl('localhost')).toThrow(/address/)
  })
})
