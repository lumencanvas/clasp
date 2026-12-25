import { describe, expect, it } from 'vitest'
import { readDevice, readJacks, readRoute } from '../../src/lib/patch-check'
import { parsePatchFile } from '../../src/lib/patch-file'
import { readRules } from '../../src/lib/rules-file'

describe('what a patch file may put on the board', () => {
  it('refuses a router or relay, which would start with flags the file chose', () => {
    expect(readDevice({ id: 'r', type: 'clasp', persistPath: '/etc', federationHub: 'ws://x', address: '0.0.0.0:7330' })).toBeNull()
    expect(readDevice({ id: 'r', protocol: 'clasp' })).toBeNull()
    // A type that says router and a protocol that says OSC: the type starts it.
    expect(readDevice({ id: 'r', type: 'clasp', protocol: 'osc' })).toBeNull()
  })

  it('keeps only the settings a device has', () => {
    const d = readDevice({ id: 'o', protocol: 'osc', name: 'Desk', port: 9000, bind: '0.0.0.0', isRemote: true, token: 'x', routerId: 'elsewhere', topics: ['/a', 3] })
    expect(d).toEqual({ id: 'o', type: 'osc', protocol: 'osc', name: 'Desk', port: 9000, bind: '0.0.0.0', topics: ['/a'] })
  })

  it('leaves out settings of the wrong kind', () => {
    expect(readDevice({ id: 'o', protocol: 'osc', port: '9000; rm', name: 5 })).toEqual({ id: 'o', type: 'osc', protocol: 'osc', name: 'OSC' })
  })

  it('drops jacks the route engine cannot read', () => {
    const jacks = readJacks({
      a: { inputs: [{ id: 'j', endpoint: { protocol: 'osc', address: '/x' }, min: 'no' }, { id: 'bad' }, null] },
      b: 'not jacks',
    })
    expect(jacks).toEqual({ a: { inputs: [{ id: 'j', name: 'j', endpoint: { protocol: 'osc', address: '/x' }, type: 'value', min: 0, max: 1, unit: '' }], outputs: [] } })
  })

  it('drops cables with broken ends', () => {
    const ok = { id: 'c', source: { protocol: 'osc' }, target: { protocol: 'clasp' }, transform: { type: 'direct' } }
    expect(readRoute(ok)).toBe(ok)
    expect(readRoute({ ...ok, jacks: { in: ['a'], out: ['b', 'c'] } })).toBeNull()
    expect(readRoute({ ...ok, source: 'osc' })).toBeNull()
    expect(readRoute({ ...ok, transform: null })).toBeNull()
  })

  it('counts the devices it left out', () => {
    const file = parsePatchFile(JSON.stringify({ patch: 1, devices: [{ id: 'r', type: 'clasp' }, { id: 'o', protocol: 'osc' }] }))
    if ('error' in file) throw new Error(file.error)
    expect(file.devices.map((d) => d.id)).toEqual(['o'])
    expect(file.refused).toBe(1)
  })
})

describe('rules from a snapshot', () => {
  it('keeps rules the relay will run and drops the rest', () => {
    const good = { id: 'g', name: 'Go', enabled: false, trigger: { type: 'on_change', address: '/a' }, conditions: [], actions: [{ type: 'set', address: '/b', value: '1' }] }
    const { rules, dropped } = readRules([good, { id: 'x', trigger: { type: 'nope' }, actions: [] }, 'junk'])
    expect(dropped).toBe(2)
    expect(rules).toHaveLength(1)
    expect(rules[0]).toMatchObject({ id: 'g', name: 'Go', enabled: false, trigger: { type: 'on_change', address: '/a' } })
  })
})
