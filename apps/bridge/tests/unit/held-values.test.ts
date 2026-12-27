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

  it('leave live values alone', () => {
    expect(toSend({ address: '/hmi/setpoint', value: 21 }, outputs)).toHaveLength(3)
  })
})
