import { describe, expect, it } from 'vitest'
import { curveAt, defaultShape, feelCurve, forgetSmoothing, partOf, settled, shapeValue } from '../../src/lib/shape'
import { evaluate } from '../../src/lib/expression'

const midiToDmx = () => defaultShape({ min: 0, max: 127 }, { min: 0, max: 255 })

describe('shaping', () => {
  it('maps the range in to the range out', () => {
    expect(shapeValue(midiToDmx(), 127, 'a')).toBe(255)
    expect(shapeValue(midiToDmx(), 0, 'a')).toBe(0)
    expect(shapeValue(midiToDmx(), 200, 'a')).toBe(255) // clamped to the range in
  })

  it('applies range, flip, feel, switch, expression, then limit', () => {
    const s = { ...midiToDmx(), flip: true }
    expect(curveAt(s, 0)).toBe(255)
    s.flip = false
    s.feel = 'easein'
    expect(curveAt(s, 0.5)).toBeCloseTo(255 * 0.25)
    s.asSwitch = true
    s.threshold = 0.3
    expect(curveAt(s, 0.5)).toBe(0) // 0.25 eased is under 0.3
    s.asSwitch = false
    s.expression = 'value / 2'
    s.limit = true
    s.floor = 40
    s.ceiling = 60
    expect(curveAt(s, 1, evaluate)).toBe(60) // 255 / 2, then limited
  })

  it('has feels that start at 0 and end at 1', () => {
    for (const f of ['linear', 'easein', 'easeout', 'scurve', 'snapup', 'easedown'] as const) {
      expect(feelCurve(f, 0)).toBeCloseTo(0)
      expect(feelCurve(f, 1)).toBeCloseTo(1)
    }
  })

  it('takes a zero span range as a switch at its top', () => {
    const s = defaultShape({ min: 1, max: 1 }, { min: 0, max: 1 })
    expect(partOf(s, 1)).toBe(1)
    expect(partOf(s, 0)).toBe(0)
  })

  it('smooths over time, not over messages, and settles', () => {
    const s = { ...defaultShape({ min: 0, max: 1 }, { min: 0, max: 100 }), smooth: 0.5 }
    forgetSmoothing('k')
    expect(shapeValue(s, 0, 'k', 0)).toBe(0)
    const half = 120 * 0.25 + 4 // the half life in ms
    expect(shapeValue(s, 1, 'k', half)).toBeCloseTo(50)
    expect(settled(s, 1, 'k')).toBe(false)
    expect(shapeValue(s, 1, 'k', half * 20)).toBeGreaterThan(99.8)
    expect(settled(s, 1, 'k')).toBe(true)
  })

  it('sends nothing for a bad expression or value, and keeps smoothing sound', () => {
    const s = { ...defaultShape({ min: 0, max: 1 }, { min: 0, max: 100 }), smooth: 0.5 }
    forgetSmoothing('n')
    expect(shapeValue(s, 0, 'n', 0)).toBe(0)
    expect(shapeValue({ ...s, expression: 'v +' }, 1, 'n', 10, evaluate)).toBeNaN()
    expect(shapeValue({ ...s, expression: 'v / 0 * 0' }, 1, 'n', 20, evaluate)).toBeNaN()
    // The NaNs were not kept: the next value smooths from 0 as before.
    expect(Number.isFinite(shapeValue(s, 1, 'n', 30))).toBe(true)
  })
})
