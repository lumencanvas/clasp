import { describe, it, expect, vi } from 'vitest'
import { generateSigningKeyPair, signData, exportKey } from '../../lib/crypto.js'

// The peer's published key, as the relay would hand it to a new subscriber.
let published = null

vi.mock('../useClasp.js', () => ({
  useClasp: () => ({
    connected: { value: true },
    set: vi.fn(),
    subscribe: (_address, cb) => {
      Promise.resolve().then(() => cb(published))
      return () => {}
    },
  }),
}))
vi.mock('../useIdentity.js', () => ({ useIdentity: () => ({ userId: { value: 'me' } }) }))
vi.mock('../../lib/storage.js', () => ({ saveSigningKey: vi.fn(), loadSigningKey: vi.fn() }))

const { useSigning } = await import('../useSigning.js')

/** A message from `fromId` signed with `pair`, the way signMessage builds it. */
async function signed(pair, fromId, text) {
  const payload = { text, fromId, msgId: `m-${text}`, timestamp: 1 }
  const canonical = JSON.stringify(payload)
  return { ...payload, signature: await signData(pair.privateKey, canonical) }
}

async function publish(pair) {
  published = { publicKey: await exportKey(pair.publicKey) }
}

describe('useSigning key rotation', () => {
  it('verifies a peer who reloaded and made a new key', async () => {
    const { verifyMessage } = useSigning()
    const first = await generateSigningKeyPair()
    await publish(first)
    expect(await verifyMessage(await signed(first, 'eve', 'one'))).toBe('verified')

    // Eve reloads: new key published, the old one is cached here.
    const second = await generateSigningKeyPair()
    await publish(second)
    expect(await verifyMessage(await signed(second, 'eve', 'two'))).toBe('verified')
  })

  it('still fails a forged signature', async () => {
    const { verifyMessage } = useSigning()
    const real = await generateSigningKeyPair()
    const forger = await generateSigningKeyPair()
    await publish(real)
    expect(await verifyMessage(await signed(forger, 'bob', 'x'))).toBe('failed')
  })
})
