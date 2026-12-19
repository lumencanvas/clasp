import { createRequire } from 'node:module'
import { describe, expect, it } from 'vitest'

// These modules reach `electron`, which only exists inside the app.
const require = createRequire(import.meta.url)
const id = require.resolve('electron')
require.cache[id] = { id, filename: id, loaded: true, exports: { app: {} } } as any
const { signalsIn, subscribeMessage } = require('../../electron/ipc/router-delivery.js')

describe('signalsIn', () => {
  it('reads SET, PUBLISH, SNAPSHOT and what a BUNDLE holds, in order', () => {
    const bundle = {
      type: 'BUNDLE',
      messages: [
        { type: 'SET', address: '/osc/a', value: 1 },
        { type: 'PUBLISH', address: '/osc/b', signal: 'event', payload: 'go' },
        { type: 'PUBLISH', address: '/osc/c', signal: 'stream', samples: [1, 2, 3] },
        { type: 'BUNDLE', messages: [{ type: 'SET', address: '/osc/d', value: null }] },
      ],
    }
    expect(signalsIn(bundle)).toEqual([
      { address: '/osc/a', value: 1 },
      { address: '/osc/b', value: 'go' },
      { address: '/osc/c', value: 3 },
      { address: '/osc/d', value: null },
    ])
    expect(signalsIn({ type: 'SNAPSHOT', params: [{ address: '/osc/a', value: 5, revision: 2 }] }))
      .toEqual([{ address: '/osc/a', value: 5, revision: 2 }])
    expect(signalsIn({ type: 'ACK' })).toEqual([])
  })
})

describe('subscribeMessage', () => {
  it('covers the namespace of a connection that sends, and is none for one that only receives', () => {
    expect(subscribeMessage({ type: 'osc', namespace: 'stage', outputAddress: '127.0.0.1:1' }))
      .toMatchObject({ type: 'SUBSCRIBE', pattern: '/stage/**' })
    expect(subscribeMessage({ type: 'dmx' }).pattern).toBe('/dmx/**')
    expect(subscribeMessage({ type: 'osc' })).toBeNull()
    expect(subscribeMessage({ type: 'sacn', mode: 'receiver' })).toBeNull()
  })
})
