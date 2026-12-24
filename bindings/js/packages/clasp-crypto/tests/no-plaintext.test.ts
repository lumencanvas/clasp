// CryptoClient fails closed: set() and emit() reject rather than send a value
// in plaintext, unless the caller asked for plaintext.

import { describe, it, expect } from 'vitest'
import { CryptoClient } from '../src/client'
import { MemoryKeyStore } from '../src/storage'
import type { ClaspLike, SubscribeLimits } from '../src/protocol'

function recorder() {
  const sent: Array<[string, unknown]> = []
  const options: Array<SubscribeLimits | undefined> = []
  const client: ClaspLike = {
    connected: true,
    set: (address, value) => void sent.push([address, value]),
    emit: (address, payload) => void sent.push([address, payload]),
    subscribe: (_pattern, _callback, limits) => {
      options.push(limits)
      return () => {}
    },
  }
  return { client, sent, options }
}

const config = () => ({ identityId: 'alice', store: new MemoryKeyStore() })

describe('CryptoClient never sends plaintext by accident', () => {
  it('rejects an address no session covers', async () => {
    const { client, sent } = recorder()
    const crypto = new CryptoClient(client, config())
    await expect(crypto.set('/other', 42)).rejects.toThrow('no encrypted session covers "/other"')
    await expect(crypto.emit('/other', 'hi')).rejects.toThrow('no encrypted session covers')
    expect(sent).toEqual([])
  })

  it('rejects while the session has no group key, also with allowPlaintext', async () => {
    for (const allowPlaintext of [false, true]) {
      const { client, sent } = recorder()
      const crypto = new CryptoClient(client, { ...config(), allowPlaintext })
      await crypto.session('/room').start()
      await expect(crypto.set('/room/x', 1)).rejects.toThrow('has no group key yet')
      await expect(crypto.emit('/room/x', 1)).rejects.toThrow('has no group key yet')
      expect(sent).toEqual([])
    }
  })

  it('rejects after the session is destroyed, and session() then makes a new one', async () => {
    const { client, sent } = recorder()
    const crypto = new CryptoClient(client, config())
    const first = crypto.session('/room')
    await first.enableEncryption()
    first.destroy()
    sent.length = 0
    await expect(crypto.set('/room/x', 1)).rejects.toThrow('Not sent')
    expect(sent).toEqual([])
    const second = crypto.session('/room')
    expect(second).not.toBe(first)
    await second.enableEncryption()
    await crypto.set('/room/x', 'secret')
    expect(JSON.stringify(sent)).not.toContain('secret')
  })

  it('allowPlaintext sends values outside every session as they are', async () => {
    const { client, sent } = recorder()
    const crypto = new CryptoClient(client, { ...config(), allowPlaintext: true })
    await crypto.set('/other', 42)
    await crypto.emit('/other', 'hi')
    expect(sent).toEqual([['/other', 42], ['/other', 'hi']])
  })

  it('subscribe() passes limits to the wrapped client', () => {
    const { client, options } = recorder()
    new CryptoClient(client, config()).subscribe('/room/**', () => {}, { maxRate: 5 })
    expect(options).toEqual([{ maxRate: 5 }])
  })
})
