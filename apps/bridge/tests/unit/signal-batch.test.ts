import { createRequire } from 'node:module'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

const require = createRequire(import.meta.url)
const { createSignalBatch } = require('../../electron/ipc/signal-batch.js')

describe('createSignalBatch', () => {
  beforeEach(() => { vi.useFakeTimers() })
  afterEach(() => { vi.useRealTimers() })

  it('sends one batch a frame with the newest value of each address', () => {
    const sent: any[] = []
    const batch = createSignalBatch((b: any) => sent.push(b), { flushMs: 33 })
    for (let i = 0; i < 44; i++) {
      for (let ch = 1; ch <= 512; ch++) batch.queue({ bridgeId: 'desk', address: `/artnet/desk/0/${ch}`, value: i + 1 })
    }
    expect(sent).toHaveLength(0)
    vi.advanceTimersByTime(33)
    expect(sent).toHaveLength(1)
    expect(sent[0].count).toBe(44 * 512)
    expect(sent[0].signals).toHaveLength(512)
    expect(sent[0].signals.every((s: any) => s.value === 44)).toBe(true)
  })

  it('keeps every event, in order, and orders values by their newest', () => {
    const sent: any[] = []
    const batch = createSignalBatch((b: any) => sent.push(b), { flushMs: 33 })
    batch.queue({ bridgeId: 'a', address: '/x', value: 1 })
    batch.queue({ bridgeId: 'a', address: '/go', value: null }, true)
    batch.queue({ bridgeId: 'a', address: '/go', value: null }, true)
    batch.queue({ bridgeId: 'a', address: '/x', value: 2 })
    batch.flush()
    expect(sent[0].signals.map((s: any) => `${s.address}=${s.value}`)).toEqual(['/go=null', '/go=null', '/x=2'])
    expect(sent[0].count).toBe(4)
  })

  it('keeps a button press and its release in one frame', () => {
    const sent: any[] = []
    const batch = createSignalBatch((b: any) => sent.push(b), { flushMs: 33 })
    batch.queue({ bridgeId: 'ipad', address: '/1/push1', value: 1 })
    batch.queue({ bridgeId: 'ipad', address: '/1/push1', value: 0 })
    batch.queue({ bridgeId: 'ipad', address: '/1/fader1', value: 0.2 })
    batch.queue({ bridgeId: 'ipad', address: '/1/fader1', value: 0.4 })
    batch.flush()
    expect(sent[0].signals.map((s: any) => `${s.address}=${s.value}`)).toEqual(['/1/push1=1', '/1/push1=0', '/1/fader1=0.4'])
  })

  it('keeps the newest when a batch is full', () => {
    const sent: any[] = []
    const batch = createSignalBatch((b: any) => sent.push(b), { flushMs: 33, maxBatch: 3 })
    for (let i = 0; i < 5; i++) batch.queue({ bridgeId: 'a', address: `/c/${i}`, value: i })
    batch.flush()
    expect(sent[0].signals.map((s: any) => s.value)).toEqual([2, 3, 4])
    expect(sent[0].count).toBe(5)
  })

  it('sends nothing when nothing came', () => {
    const send = vi.fn()
    const batch = createSignalBatch(send)
    batch.flush()
    expect(send).not.toHaveBeenCalled()
  })
})
