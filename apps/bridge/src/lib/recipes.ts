// Recipes: a known pattern of jacks and cables between two devices. The
// user picks (or sets up) the devices; the recipe adds the rest.

import type { Protocol, SignalEndpoint } from './types'
import type { Jack, Side } from './patch-model'
import type { Shape } from './shape'

export type JackTemplate = Omit<Jack, 'id' | 'endpoint'> & { endpoint: Omit<SignalEndpoint, 'protocol'> }

export interface RecipeEnd {
  /** Devices of these protocols fit; `test` and `studio` are the built in ones. */
  protocols: (Protocol | 'test' | 'studio')[]
  /** The category to set up when none fits. */
  category: string
  /** Jacks to add; none means use the device's own (the test signals). */
  jacks: JackTemplate[]
}

export interface Recipe {
  id: string
  /** The picker that shows it. */
  side: Side
  from: string
  to: string
  blurb: string
  input: RecipeEnd
  output: RecipeEnd
  /** [input jack index, output jack index, shape changes]. */
  cables: [number, number, Partial<Shape>?][]
}

const range = (n: number) => Array.from({ length: n }, (_, i) => i + 1)
const LIGHTS: Protocol[] = ['artnet', 'sacn', 'dmx']

export const RECIPES: Recipe[] = [
  {
    id: 'knobs-dimmers',
    side: 'in',
    from: 'Eight knobs',
    to: 'eight dimmers',
    blurb: 'MIDI CC 1 to 8 on channel 1, to DMX channels 1 to 8',
    input: {
      protocols: ['midi'],
      category: 'controller',
      jacks: range(8).map((n) => ({
        name: `Knob ${n}`,
        endpoint: { midiType: 'cc', midiChannel: 1, midiNumber: n },
        type: 'value', min: 0, max: 127, unit: '',
      })),
    },
    output: {
      protocols: LIGHTS,
      category: 'lights-net',
      jacks: range(8).map((n) => ({
        name: `Dimmer ${n}`,
        endpoint: { dmxChannel: n },
        type: 'value', min: 0, max: 255, unit: '',
      })),
    },
    cables: range(8).map((n) => [n - 1, n - 1] as [number, number]),
  },
  {
    id: 'faders-resolume',
    side: 'in',
    from: 'Four faders on a tablet',
    to: 'Resolume layers',
    blurb: 'TouchOSC /1/fader1 to 4, to layer opacity',
    input: {
      protocols: ['osc'],
      category: 'app',
      jacks: range(4).map((n) => ({
        name: `Fader ${n}`,
        endpoint: { address: `/1/fader${n}` },
        type: 'value', min: 0, max: 1, unit: '',
      })),
    },
    output: {
      protocols: ['osc'],
      category: 'visuals',
      jacks: range(4).map((n) => ({
        name: `Layer ${n} opacity`,
        endpoint: { address: `/composition/layers/${n}/video/opacity` },
        type: 'value', min: 0, max: 1, unit: '',
      })),
    },
    cables: range(4).map((n) => [n - 1, n - 1, { smooth: 0.2 }] as [number, number, Partial<Shape>]),
  },
  {
    id: 'faders-lights',
    side: 'in',
    from: 'Four faders on a tablet',
    to: 'four dimmers',
    blurb: 'TouchOSC /1/fader1 to 4, to DMX channels 1 to 4',
    input: {
      protocols: ['osc'],
      category: 'app',
      jacks: range(4).map((n) => ({
        name: `Fader ${n}`,
        endpoint: { address: `/1/fader${n}` },
        type: 'value', min: 0, max: 1, unit: '',
      })),
    },
    output: {
      protocols: LIGHTS,
      category: 'lights-net',
      jacks: range(4).map((n) => ({
        name: `Dimmer ${n}`,
        endpoint: { dmxChannel: n },
        type: 'value', min: 0, max: 255, unit: '',
      })),
    },
    cables: range(4).map((n) => [n - 1, n - 1, { smooth: 0.1 }] as [number, number, Partial<Shape>]),
  },
  {
    id: 'test-lights',
    side: 'out',
    from: 'Test signals',
    to: 'three lights',
    blurb: 'a slow fade, a flicker and a beat on DMX channels 1 to 3',
    input: { protocols: ['test'], category: 'test', jacks: [] },
    output: {
      protocols: LIGHTS,
      category: 'lights-net',
      jacks: range(3).map((n) => ({
        name: `Light ${n}`,
        endpoint: { dmxChannel: n },
        type: 'value', min: 0, max: 255, unit: '',
      })),
    },
    cables: [[0, 0, { feel: 'scurve' }], [1, 1], [2, 2]],
  },
  {
    id: 'knob-synth',
    side: 'out',
    from: 'A knob',
    to: 'a synth filter',
    blurb: 'CC 1 in, CC 74 (cutoff) out, eased',
    input: {
      protocols: ['midi'],
      category: 'controller',
      jacks: [{ name: 'Knob 1', endpoint: { midiType: 'cc', midiChannel: 1, midiNumber: 1 }, type: 'value', min: 0, max: 127, unit: '' }],
    },
    output: {
      protocols: ['midi'],
      category: 'synth',
      jacks: [{ name: 'Cutoff', endpoint: { midiType: 'cc', midiChannel: 1, midiNumber: 74 }, type: 'value', min: 0, max: 127, unit: '' }],
    },
    cables: [[0, 0, { feel: 'easein', smooth: 0.15 }]],
  },
]

/** The starter board on a first run: test signals into the Studio. */
export const STARTER_OUT: JackTemplate[] = [
  { name: 'Level', endpoint: { address: '/demo/level' }, type: 'value', min: 0, max: 100, unit: '%' },
  { name: 'Pulse', endpoint: { address: '/demo/pulse' }, type: 'hit', min: 0, max: 1, unit: '' },
]
