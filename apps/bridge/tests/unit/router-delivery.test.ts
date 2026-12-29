import { createRequire } from 'node:module'
import { describe, expect, it } from 'vitest'

// These modules reach `electron`, which only exists inside the app.
const require = createRequire(import.meta.url)
const id = require.resolve('electron')
require.cache[id] = { id, filename: id, loaded: true, exports: { app: {} } } as any
const { signalsIn, subscribeMessage, toDeliver } = require('../../electron/ipc/router-delivery.js')
const { createEchoes } = require('../../electron/ipc/echoes.js')

const link = () => ({ echoes: createEchoes(), restored: new Map() })
const set = (address: string, value: unknown) => ({ type: 'SET', address, value })
const held = (address: string, value: unknown) => ({ type: 'SNAPSHOT', params: [{ address, value, revision: 1 }] })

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

describe('toDeliver', () => {
  const osc = { type: 'osc', outputAddress: '127.0.0.1:9000' }
  const plc = { type: 's7', writes: true, namespace: '/s7/press' }

  it("gives a PLC what the router held only marked held: a setpoint from before a restart is not a write", () => {
    const c = link()
    // The gateway never writes it; it clears quality left from before.
    expect(toDeliver(plc, c, held('/s7/press/setpoint', 120))).toEqual([{ address: '/s7/press/setpoint', value: 120, held: true }])
    expect(toDeliver(plc, c, held('/s7/press/_quality/temp', 'timed out'))).toEqual([{ address: '/s7/press/_quality/temp', value: 'timed out', held: true }])
    expect(toDeliver(plc, c, set('/s7/press/setpoint', 125))).toEqual([{ address: '/s7/press/setpoint', value: 125 }])
  })

  it("knows the gateway's own reading coming back after a snapshot that held the same value", () => {
    for (const config of [plc, osc]) {
      const c = link()
      const address = config === plc ? '/s7/press/count' : '/osc/count'
      c.echoes.sent(address, 7)
      toDeliver(config, c, held(address, 7))
      expect(toDeliver(config, c, set(address, 7))).toEqual([])
      // Someone else writing the same value later still goes out.
      expect(toDeliver(config, c, set(address, 7))).toEqual([{ address, value: 7 }])
    }
  })

  it('restores held values to other outputs once', () => {
    const c = link()
    expect(toDeliver(osc, c, held('/osc/a', 1))).toEqual([{ address: '/osc/a', value: 1 }])
    expect(toDeliver(osc, c, held('/osc/a', 1))).toEqual([])
    expect(toDeliver(osc, c, held('/elsewhere/a', 1))).toEqual([])
  })

  it('gives a PLC with its writes off nothing at all', () => {
    expect(toDeliver({ ...plc, writes: false }, link(), set('/s7/press/setpoint', 1))).toEqual([])
  })
})
