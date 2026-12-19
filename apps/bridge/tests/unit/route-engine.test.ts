import { describe, expect, it } from 'vitest'
import { createRouteEngine, matchesSource } from '../../src/lib/route-engine'
import type { Signal, SignalEndpoint, SignalRoute, TransformConfig } from '../../src/lib/types'

const route = (
  source: SignalEndpoint,
  target: SignalEndpoint,
  transform: TransformConfig = { type: 'direct' },
  id = 'r1'
): SignalRoute => ({ id, enabled: true, source, target, transform })

const toLevel: TransformConfig = { type: 'scale', scaleInMin: 0, scaleInMax: 1, scaleOutMin: 0, scaleOutMax: 255 }

function run(r: SignalRoute, signal: Signal, connections: any[] = []) {
  const { outputs, problems } = createRouteEngine().process(signal, [r], connections)
  return outputs.length
    ? { address: outputs[0].address, value: outputs[0].value }
    : { problem: problems[0]?.message }
}

describe('matchesSource', () => {
  it('matches every protocol by its own signals and address', () => {
    for (const [protocol, address] of [
      ['osc', '/osc/a'], ['sacn', '/sacn/1/2'], ['mqtt', '/mqtt/s/t'], ['http', '/http/x'],
      ['websocket', '/ws/x'], ['socketio', '/socketio/message'], ['clasp', '/any'],
    ] as const) {
      expect(matchesSource({ protocol, address }, { protocol, address }), protocol).toBe(true)
      expect(matchesSource({ protocol, address }, { protocol }), protocol).toBe(true)
      expect(matchesSource({ protocol, address }, { protocol, address: '/other' }), protocol).toBe(false)
    }
  })

  it('does not match the copy of a signal the router shows as clasp', () => {
    expect(matchesSource({ protocol: 'clasp', address: '/osc/a' }, { protocol: 'osc', address: '/osc/a' })).toBe(false)
  })

  it('reads an address without the namespace', () => {
    expect(matchesSource({ protocol: 'osc', address: '/osc/a' }, { protocol: 'osc', address: '/a' })).toBe(true)
  })

  it('reads universe and channel from the address', () => {
    for (const protocol of ['artnet', 'sacn', 'dmx'] as const) {
      const signal = { protocol, address: `/stage/${protocol}/3/17` }
      expect(matchesSource(signal, { protocol, dmxUniverse: 3, dmxChannel: 17 })).toBe(true)
      expect(matchesSource(signal, { protocol, dmxUniverse: 3, dmxChannel: 18 })).toBe(false)
      expect(matchesSource(signal, { protocol, dmxUniverse: 0 })).toBe(false)
      // A cleared form field is '' and means any.
      expect(matchesSource(signal, { protocol, dmxChannel: '' as any })).toBe(true)
    }
  })

  it('reads MIDI channel (1 to 16), type and number', () => {
    const cc = { protocol: 'midi' as const, address: '/midi/default/ch/0/cc/74', value: 1 }
    expect(matchesSource(cc, { protocol: 'midi', midiType: 'cc', midiChannel: 1, midiNumber: 74 })).toBe(true)
    expect(matchesSource(cc, { protocol: 'midi', midiChannel: 2 })).toBe(false)
    expect(matchesSource(cc, { protocol: 'midi', midiType: 'noteon' })).toBe(false)
    const note = { protocol: 'midi' as const, address: '/midi/default/ch/9/note', value: { note: 36, velocity: 90, on: true } }
    expect(matchesSource(note, { protocol: 'midi', midiType: 'noteon', midiChannel: 10, midiNumber: 36 })).toBe(true)
    expect(matchesSource(note, { protocol: 'midi', midiType: 'noteoff' })).toBe(false)
  })
})

describe('route outputs', () => {
  const fader = { protocol: 'osc' as const, address: '/osc/1/fader1', value: 0.5 }

  it('sets a whole level at the universe and channel', () => {
    const r = route({ protocol: 'osc' }, { protocol: 'sacn', dmxUniverse: 2, dmxChannel: 9 }, toLevel)
    expect(run(r, fader)).toEqual({ address: '/sacn/2/9', value: 128 })
  })

  it('uses the connection when the target leaves things out', () => {
    const artnet = { type: 'artnet', subnet: 1, universe: 2, namespace: 'lights' }
    const r = route({ protocol: 'osc' }, { protocol: 'artnet', dmxChannel: 5 }, toLevel)
    expect(run(r, fader, [artnet])).toEqual({ address: '/lights/18/5', value: 128 })
  })

  it('puts an address under the target namespace', () => {
    expect(run(route({ protocol: 'osc' }, { protocol: 'mqtt', address: 'lamp' }), fader).address).toBe('/mqtt/lamp')
    expect(run(route({ protocol: 'osc' }, { protocol: 'mqtt' }), fader).address).toBe('/mqtt/1/fader1')
    expect(run(route({ protocol: 'osc' }, { protocol: 'clasp', address: '/lamp' }), fader).address).toBe('/lamp')
    const resolume = [{ type: 'osc' }, { type: 'osc', namespace: '/resolume' }]
    const r = route({ protocol: 'osc', address: '/osc/**' }, { protocol: 'osc', address: '/resolume/**' })
    expect(run(r, fader, resolume).address).toBe('/resolume/1/fader1')
  })

  it('makes MIDI messages', () => {
    const cc = route({ protocol: 'osc' }, { protocol: 'midi', midiChannel: 1, midiNumber: 7 }, { ...toLevel, scaleOutMax: 127 })
    expect(run(cc, fader)).toEqual({ address: '/midi/default/ch/0/cc/7', value: 64 })
    const note = route({ protocol: 'osc' }, { protocol: 'midi', midiType: 'noteon', midiNumber: 60 }, { ...toLevel, scaleOutMax: 127 })
    expect(run(note, fader)).toEqual({ address: '/midi/default/ch/0/note', value: { note: 60, velocity: 64, on: true } })
    expect(run(route({ protocol: 'osc' }, { protocol: 'midi' }), fader).problem).toMatch(/number/)
  })

  it('passes text through a direct route', () => {
    const r = route({ protocol: 'mqtt' }, { protocol: 'clasp', address: '/scene' })
    expect(run(r, { protocol: 'mqtt', address: '/mqtt/scene', value: 'blue' }).value).toBe('blue')
  })
})

describe('loops', () => {
  it('refuses a route whose target is its own source', () => {
    const signal = { protocol: 'clasp' as const, address: '/a/x', value: 1 }
    expect(run(route({ protocol: 'clasp', address: '/a/**' }, { protocol: 'clasp', address: '/a/y' }), signal).problem)
      .toMatch(/loop/)
    expect(run(route({ protocol: 'clasp', address: '/a/*' }, { protocol: 'osc', address: '/osc/x' }), signal).address)
      .toBe('/osc/x')
    const osc = { protocol: 'osc' as const, address: '/osc/a', value: 1 }
    expect(run(route({ protocol: 'osc', address: '/osc/a' }, { protocol: 'osc' }), osc).problem).toMatch(/loop/)
  })

  it('stops two routes that feed each other after one round', () => {
    const engine = createRouteEngine()
    const routes = [
      route({ protocol: 'clasp', address: '/a' }, { protocol: 'clasp', address: '/b' }, { type: 'direct' }, 'ab'),
      route({ protocol: 'clasp', address: '/b' }, { protocol: 'clasp', address: '/a' }, { type: 'direct' }, 'ba'),
    ]
    const seen: string[] = []
    let signals: Signal[] = [{ protocol: 'clasp', address: '/a', value: 1 }]
    for (let round = 0; round < 10 && signals.length; round++) {
      signals = signals.flatMap((s) => engine.process(s, routes, []).outputs)
        .map(({ address, value }) => {
          seen.push(address)
          return { protocol: 'clasp' as const, address, value }
        })
    }
    expect(seen).toEqual(['/b', '/a'])
    // A new write of the same value runs them again.
    expect(engine.process({ protocol: 'clasp', address: '/a', value: 1 }, routes, []).outputs).toHaveLength(1)
  })
})
