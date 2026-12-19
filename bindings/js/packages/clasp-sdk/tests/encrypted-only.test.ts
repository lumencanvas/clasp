// `encrypted: true` and rooms: nothing leaves in plaintext where the caller
// asked for encryption.

import { describe, expect, it, vi } from 'vitest'
import { EasyClient } from '../src/easy'

function setup(options = {}) {
  const sent: Array<[string, unknown]> = []
  const record = (address: string, value: unknown) => void sent.push([address, value])
  const inner = {
    session: 'me',
    connected: true,
    set: record,
    emit: record,
    stream: record,
    gesture: (address: string, _id: number, _phase: string, payload: unknown) => record(address, payload),
    timeline: record,
    bundle: (messages: unknown) => record('bundle', messages),
    on: vi.fn(() => () => {}),
    subscribe: vi.fn(() => () => {}),
    close: () => {},
  }
  return { c: new EasyClient(inner as any, 'ws://localhost:7330', options), sent, inner }
}

describe('encrypted: true', () => {
  it('refuses every kind of send outside a room and names room()', async () => {
    const { c, sent } = setup({ encrypted: true })
    await expect(c.set('/a', 'secret')).rejects.toThrow('c.room(')
    await expect(c.emit('/a', 'secret')).rejects.toThrow('c.room(')
    expect(() => c.stream('/a', 'secret')).toThrow('c.room(')
    expect(() => c.gesture('/a', 1, 'start', 'secret')).toThrow('c.room(')
    expect(() => c.timeline('/a', [])).toThrow('c.room(')
    expect(() => c.bundle([{ set: ['/a', 'secret'] }])).toThrow('c.room(')
    expect(sent).toEqual([])
  })

  it('sends under a room, encrypted', async () => {
    const { c, sent } = setup({ encrypted: true })
    await c.room('/chat', { password: 'pw' })
    sent.length = 0
    await c.set('/chat/1', 'secret')
    await c.emit('/chat/ping', 'secret')
    expect(sent.map(([address]) => address)).toEqual(['/chat/1', '/chat/ping'])
    expect(sent.every(([, value]) => (value as any)._e2e === 1)).toBe(true)
    expect(JSON.stringify(sent)).not.toContain('secret')
    await expect(c.set('/chatter', 'secret')).rejects.toThrow('Not sent')
  })
})

describe('a room on an ordinary client', () => {
  it('encrypts set() under it and refuses the calls that cannot encrypt', async () => {
    const { c, sent } = setup()
    await c.room('/chat')
    sent.length = 0
    await c.set('/chat/1', 'secret')
    expect((sent[0][1] as any)._e2e).toBe(1)
    expect(() => c.stream('/chat/1', 'secret')).toThrow('does not encrypt')
    expect(() => c.bundle([{ set: ['/open', 1] }, { emit: ['/chat/1', 'secret'] }])).toThrow('does not encrypt')
    expect(sent).toHaveLength(1)
    await c.set('/open', 1)
    expect(sent[1]).toEqual(['/open', 1])
  })

  it('does not send plaintext while the room is being joined', async () => {
    const { c, sent } = setup()
    const joining = c.room('/chat')
    await c.set('/chat/1', 'secret').catch(() => {})
    await joining
    expect(JSON.stringify(sent)).not.toContain('secret')
  })

  it('can be joined again after it was destroyed', async () => {
    const { c } = setup()
    const first = await c.room('/chat')
    first.destroy()
    const second = await c.room('/chat')
    expect(second).not.toBe(first)
    expect(second.encrypted).toBe(true)
  })

  it('on() keeps its limits', async () => {
    const { c, inner } = setup()
    await c.room('/chat')
    c.on('/chat/**', () => {}, { maxRate: 5 })
    expect(inner.subscribe).toHaveBeenLastCalledWith('/chat/**', expect.any(Function), { maxRate: 5 })
  })
})
