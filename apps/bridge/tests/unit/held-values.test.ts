import { describe, expect, it } from 'vitest'
import { toSend } from '../../src/lib/industrial'

const outputs = [
  { protocol: 's7', address: '/setpoint' },
  { protocol: 'osc', address: '/fader' },
  { protocol: 'bacnet', address: '/fan' },
]

describe('values the router held from before', () => {
  it('reach no industrial device through a cable', () => {
    const sent = toSend({ address: '/hmi/setpoint', value: 21, held: true }, outputs)
    expect(sent.map((o) => o.protocol)).toEqual(['osc'])
  })

  it('reach no gateway through the router at its namespace', () => {
    const toRouter = [
      { protocol: 'clasp', address: '/s7/db1/setpoint' },
      { protocol: 'clasp', address: '/s7' },
      { protocol: 'clasp', address: '/s7x/other' },
      { protocol: 'clasp', address: '/hmi/echo' },
    ]
    const sent = toSend({ address: '/hmi/setpoint', value: 21, held: true }, toRouter, ['/s7'])
    expect(sent.map((o) => o.address)).toEqual(['/s7x/other', '/hmi/echo'])
    expect(toSend({ address: '/hmi/setpoint', value: 21 }, toRouter, ['/s7'])).toHaveLength(4)
  })

  it('leave live values alone', () => {
    expect(toSend({ address: '/hmi/setpoint', value: 21 }, outputs)).toHaveLength(3)
  })
})
