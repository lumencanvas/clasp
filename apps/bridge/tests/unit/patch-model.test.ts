import { describe, expect, it } from 'vitest'
import { endpointOn, makeCable, namespaceFor, receives, sameEndpoint, sends } from '../../src/lib/patch-model'
import { createRouteEngine } from '../../src/lib/route-engine'

const conn = (c: any) => ({ id: c.name, protocol: c.type, ...c })

describe('who sends and who receives', () => {
  it('reads it from the settings', () => {
    expect(sends({ type: 'midi', inputPort: 'Keys' } as any)).toBe(true)
    expect(sends({ type: 'midi' } as any)).toBe(false)
    expect(sends({ type: 'dmx' } as any)).toBe(false)
    expect(sends({ type: 'artnet', port: 6454 } as any)).toBe(true)
    expect(sends({ type: 'artnet', port: 0 } as any)).toBe(false) // an output only
    expect(sends({ type: 'sacn', mode: 'sender' } as any)).toBe(false)
    expect(receives({ type: 'osc' } as any)).toBe(false)
    expect(receives({ type: 'osc', outputAddress: '127.0.0.1:7000' } as any)).toBe(true)
    expect(receives({ type: 'sacn' } as any)).toBe(false)
  })
})

describe('namespaces', () => {
  it('gives each device its own, never one taken', () => {
    expect(namespaceFor('osc', 'Phone TouchOSC', [])).toBe('/osc/phone-touchosc')
    expect(namespaceFor('osc', 'Phone TouchOSC', ['/osc/phone-touchosc'])).not.toBe('/osc/phone-touchosc')
  })
})

describe('endpoints on a device', () => {
  const rig = conn({ type: 'artnet', name: 'rig', namespace: '/artnet/rig', port: 0, outputAddress: '127.0.0.1:6454', universe: 2 })
  const synth = conn({ type: 'midi', name: 'synth', namespace: '/midi/synth', outputPort: 'Synth' })
  const app = conn({ type: 'osc', name: 'app', namespace: '/osc/app', bind: '0.0.0.0', port: 9000 })

  it('puts addresses under the device namespace', () => {
    expect(endpointOn(app, 'in', { address: '/1/fader1' }).address).toBe('/osc/app/1/fader1')
    expect(endpointOn(app, 'in', {}).address).toBe('/osc/app/**')
    expect(endpointOn(rig, 'out', { dmxChannel: 5 })).toMatchObject({ address: '/artnet/rig/2/5', dmxUniverse: 2 })
    expect(endpointOn(synth, 'out', { midiType: 'cc', midiChannel: 1, midiNumber: 74 }).address).toBe('/midi/synth/default/ch/0/cc/74')
    expect(endpointOn(synth, 'out', { midiType: 'noteon', midiChannel: 10, midiNumber: 36 }).address).toBe('/midi/synth/default/ch/9/note')
    expect(endpointOn(null, 'out', { address: '/demo/level' })).toEqual({ protocol: 'clasp', address: '/demo/level' })
  })

  it('makes cables the route engine runs to that device and no other', () => {
    const other = conn({ type: 'artnet', name: 'other', namespace: '/artnet/other', port: 0, outputAddress: '127.0.0.1:6455' })
    const fader = { id: 'j1', name: 'Fader', type: 'value', min: 0, max: 1, unit: '', endpoint: endpointOn(app, 'in', { address: '/1/fader1' }) }
    const dimmer = { id: 'j2', name: 'Dimmer', type: 'value', min: 0, max: 255, unit: '', endpoint: endpointOn(rig, 'out', { dmxChannel: 1 }) }
    const cable = makeCable({ device: 'app', jack: fader as any }, { device: 'rig', jack: dimmer as any })
    const { outputs, problems } = createRouteEngine().process(
      { protocol: 'osc', address: '/osc/app/1/fader1', value: 0.5, bridgeId: 'app' } as any,
      [cable],
      [app, rig, other] as any
    )
    expect(problems).toEqual([])
    expect(outputs).toHaveLength(1)
    expect(outputs[0].address).toBe('/artnet/rig/2/1')
    expect(outputs[0].value).toBe(128) // DMX takes whole steps
  })

  it('makes a hit land as the top of the target range', () => {
    const pad = { id: 'p', name: 'Pad', type: 'hit', min: 0, max: 1, unit: '', endpoint: endpointOn(app, 'in', { address: '/1/push1' }) }
    const strobe = { id: 's', name: 'Strobe', type: 'value', min: 0, max: 255, unit: '', endpoint: endpointOn(rig, 'out', { dmxChannel: 9 }) }
    const cable = makeCable({ device: 'app', jack: pad as any }, { device: 'rig', jack: strobe as any })
    const run = (value: number) => createRouteEngine().process({ protocol: 'osc', address: '/osc/app/1/push1', value, bridgeId: 'app' } as any, [cable], [app, rig] as any).outputs[0]?.value
    expect(run(0.2)).toBe(255)
    expect(run(0)).toBe(0)
  })
})

describe('same endpoint', () => {
  it('matches on protocol, address and MIDI fields', () => {
    const a = { protocol: 'osc', address: '/osc/app/1/fader1' } as any
    expect(sameEndpoint(a, { ...a })).toBe(true)
    expect(sameEndpoint(a, { ...a, address: '/osc/app/1/fader2' })).toBe(false)
    const cc = { protocol: 'midi', address: '/midi/keys/**', midiType: 'cc', midiChannel: 1, midiNumber: 1 } as any
    expect(sameEndpoint(cc, { ...cc, midiNumber: 2 })).toBe(false)
  })
})
