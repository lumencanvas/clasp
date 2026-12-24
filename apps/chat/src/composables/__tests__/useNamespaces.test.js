// Namespace passwords: the meta carries a salt and a check value, never
// the password or a hash a client could send back. The relay hides
// `__auth` paths from everyone, so a check kept there could never be read.
import { describe, it, expect, vi, beforeEach } from 'vitest'
import { ref } from 'vue'

const h = vi.hoisted(() => ({ state: new Map(), writes: [] }))

vi.mock('../useClasp.js', () => ({
  useClasp: () => ({
    connected: ref(true),
    client: ref(null),
    set: (address, value) => {
      h.writes.push({ address, value })
      h.state.set(address, value)
    },
    subscribe: (pattern, cb) => {
      // Like the relay: a hidden path never answers
      if (!pattern.includes('/__auth') && h.state.has(pattern)) {
        const value = h.state.get(pattern)
        setTimeout(() => cb(value, pattern), 0)
      }
      return () => {}
    },
  }),
}))
vi.mock('../useIdentity.js', () => ({
  useIdentity: () => ({ userId: ref('creator'), displayName: ref('Creator') }),
}))

import { useNamespaces } from '../useNamespaces.js'

const META = '/chat/registry/ns-meta/games'

describe('namespace passwords', () => {
  beforeEach(() => {
    h.state.clear()
    h.writes.length = 0
  })

  it('a password namespace asks for its password and checks it', async () => {
    const { createNamespace, lookupNamespace, unlockNamespace } = useNamespaces()
    await createNamespace('games', { password: 'hunter22' })

    const meta = h.state.get(META)
    expect(meta.passwordSalt).toBeTruthy()
    expect(meta.passwordCheck).toBeTruthy()
    expect(JSON.stringify(h.writes)).not.toContain('hunter22')
    expect(h.writes.some((w) => w.address.includes('__auth') && w.value)).toBe(false)

    expect((await lookupNamespace('games')).hasPassword).toBe(true)
    expect(await unlockNamespace('games', 'wrong')).toBe(false)
    expect(await unlockNamespace('games', 'hunter22')).toBe(true)
  }, 20000)

  it('a namespace without a password opens for anyone', async () => {
    const { createNamespace, lookupNamespace, unlockNamespace } = useNamespaces()
    await createNamespace('games')
    expect((await lookupNamespace('games')).hasPassword).toBe(false)
    expect(await unlockNamespace('games', '')).toBe(true)
  })

  it('removing the password takes the check out of the meta', async () => {
    const { createNamespace, changeNamespacePassword, lookupNamespace } = useNamespaces()
    await createNamespace('games', { password: 'hunter22' })
    await changeNamespacePassword('games', null)
    expect(h.state.get(META)).not.toHaveProperty('passwordCheck')
    expect((await lookupNamespace('games')).hasPassword).toBe(false)
  })
})
