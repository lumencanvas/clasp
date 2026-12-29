import { describe, expect, it } from 'vitest'
import { devicesIntoGateways, fileCablesOff } from '../../src/lib/file-cables'
import { targetAddress } from '../../src/lib/route-engine'
import type { SignalRoute } from '../../src/lib/types'

const cable = (target: SignalRoute['target'], out?: [string, string]): SignalRoute => ({
  id: `c${Math.random()}`,
  enabled: true,
  source: { protocol: 'clasp', address: '/bridge/test/fast' },
  target,
  transform: { type: 'direct' },
  ...(out ? { jacks: { in: ['test', 't0'], out } } : {}),
} as SignalRoute)

// A PLC already on this computer, writes on.
const here = [{ id: 'plc', protocol: 's7', type: 's7', name: 'Press', namespace: '/s7/press' }] as any[]
// A PLC the file brings (its writes are always off).
const brought = [{ id: 'mine', protocol: 's7', type: 's7', name: 'Mine', namespace: '/s7/mine' }] as any[]

describe('cables from a file', () => {
  it('are bypassed when they could write to a PLC the file did not bring', () => {
    const routes = [
      cable({ protocol: 's7', address: '/s7/press/speed' }, ['plc', 'j1']),
      cable({ protocol: 's7', address: '/s7/press/speed' }, ['mine', 'j1']),
      cable({ protocol: 's7', address: '/speed' }, ['mine', 'j1']),
      cable({ protocol: 'clasp', address: '/s7/press/speed' }, ['studio', 'j1']),
      cable({ protocol: 'clasp', address: '/s7/**' }, ['studio', 'j2']),
      cable({ protocol: 's7', address: '/s7/press/speed' }),
    ]
    const { routes: out, off } = fileCablesOff(routes, brought, here)
    expect(off).toBe(6)
    expect(out.every((r) => r.enabled === false)).toBe(true)
  })

  it('keep the ones into what the file brought and away from PLCs', () => {
    const routes = [
      cable({ protocol: 's7', address: '/s7/mine/speed' }, ['mine', 'j1']),
      cable({ protocol: 'clasp', address: '/lights/level' }, ['studio', 'j1']),
      cable({ protocol: 'osc', address: '/osc/fader' }, ['desk', 'j1']),
    ]
    const { routes: out, off } = fileCablesOff(routes, brought, here)
    expect(off).toBe(0)
    expect(out.every((r) => r.enabled)).toBe(true)
  })

  it('judge a device the file replaces as its own', () => {
    const replaced = [{ ...brought[0], id: 'plc', namespace: '/s7/press' }]
    const { off } = fileCablesOff([cable({ protocol: 's7', address: '/s7/press/speed' }, ['plc', 'j1'])], replaced, here)
    expect(off).toBe(0)
  })
})

describe('a cable to an industrial device', () => {
  const signal = { address: '/bridge/test/fast', value: 1, protocol: 'clasp' as const }
  it('is refused at an address outside every device of the kind', () => {
    const r = targetAddress(cable({ protocol: 's7', address: '/speed' }), signal, here)
    expect(r).toEqual({ error: '/speed is under no s7 device\'s namespace' })
  })
  it('is refused with no point', () => {
    const r = targetAddress(cable({ protocol: 's7' }), signal, here)
    expect('error' in r).toBe(true)
  })
  it('reaches a point under a device', () => {
    expect(targetAddress(cable({ protocol: 's7', address: '/s7/press/speed' }), signal, here)).toEqual({ address: '/s7/press/speed' })
  })
})

describe('devices from a file', () => {
  it('are not started when their addresses are a PLC\'s', () => {
    const file = [
      { id: 'o1', protocol: 'osc', type: 'osc', name: 'Into the press', namespace: '/s7/press' },
      { id: 'o2', protocol: 'osc', type: 'osc', name: 'Above them all', namespace: '/s7' },
      { id: 'o3', protocol: 'osc', type: 'osc', name: 'Into mine', namespace: '/s7/mine/sp' },
      { id: 'o4', protocol: 'osc', type: 'osc', name: 'Its own', namespace: '/osc/pad' },
      { id: 'o5', protocol: 'osc', type: 'osc', name: 'Near', namespace: '/s7/pressure' },
      ...brought,
    ] as any[]
    const names = devicesIntoGateways(file, here).map((d) => d.name)
    expect(names).toEqual(['Into the press', 'Above them all', 'Into mine'])
  })
})
