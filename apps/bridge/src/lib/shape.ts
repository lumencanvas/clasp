// Shaping: what a cable does to a value on its way across. One panel of
// plain controls in place of a transform chain, applied in a fixed order:
// range, flip, feel, switch, then limit and smooth on the way out.

export type Feel = 'linear' | 'easein' | 'easeout' | 'scurve' | 'snapup' | 'easedown'

export interface Shape {
  /** The incoming range, in the source's own units. */
  inMin: number
  inMax: number
  /** The outgoing range, in the target's own units. */
  outMin: number
  outMax: number
  feel: Feel
  /** 0 passes values straight through; near 1 follows slowly. */
  smooth: number
  flip: boolean
  /** Keep the output between floor and ceiling (output units). */
  limit: boolean
  floor: number
  ceiling: number
  /** Send outMax past the threshold and outMin below it. */
  asSwitch: boolean
  /** Where the switch flips, as a part of the incoming range (0 to 1). */
  threshold: number
  /** Pro: an expression on the shaped value, `value` or `x`. */
  expression?: string
  /** Pro: at most this many sends a second (0 is no cap). */
  maxRate?: number
}

export const FEELS: { id: Feel; label: string }[] = [
  { id: 'linear', label: 'Linear' },
  { id: 'easein', label: 'Ease in' },
  { id: 'easeout', label: 'Ease out' },
  { id: 'scurve', label: 'S-curve' },
  { id: 'snapup', label: 'Snap up' },
  { id: 'easedown', label: 'Ease down' },
]

export function feelCurve(feel: Feel, t: number): number {
  switch (feel) {
    case 'easein': return t * t
    case 'easeout': return 1 - (1 - t) * (1 - t)
    case 'scurve': return t * t * (3 - 2 * t)
    case 'snapup': return t * t * t * t
    case 'easedown': return Math.sqrt(t)
    default: return t
  }
}

export function defaultShape(
  input: { min: number; max: number },
  output: { min: number; max: number }
): Shape {
  return {
    inMin: input.min,
    inMax: input.max,
    outMin: output.min,
    outMax: output.max,
    feel: 'linear',
    smooth: 0,
    flip: false,
    limit: false,
    floor: output.min,
    ceiling: output.max,
    asSwitch: false,
    threshold: 0.5,
  }
}

/** The incoming value as a part of the range, 0 to 1. */
export function partOf(shape: Shape, value: number): number {
  const span = shape.inMax - shape.inMin
  if (span === 0 || !Number.isFinite(span)) return value >= shape.inMax ? 1 : 0
  return Math.min(1, Math.max(0, (value - shape.inMin) / span))
}

/**
 * The value the curve gives for a part of the range, before smoothing:
 * what the inspector draws.
 */
export function curveAt(shape: Shape, t: number, evaluate?: (text: string, v: number) => number): number {
  let p = shape.flip ? 1 - t : t
  p = feelCurve(shape.feel, p)
  if (shape.asSwitch) p = p >= shape.threshold ? 1 : 0
  let out = shape.outMin + p * (shape.outMax - shape.outMin)
  if (shape.expression && evaluate) {
    // One that does not compile sends nothing on this cable (NaN is
    // dropped downstream) and does not stop the others.
    try {
      out = evaluate(shape.expression, out)
    } catch {
      return NaN
    }
  }
  if (shape.limit) {
    const lo = Math.min(shape.floor, shape.ceiling)
    const hi = Math.max(shape.floor, shape.ceiling)
    out = Math.min(hi, Math.max(lo, out))
  }
  return out
}

/** Smoothing state, per cable. */
const smoothed = new Map<string, { value: number; at: number }>()

/**
 * One value across a cable. `key` holds smoothing per cable; `now` is in
 * milliseconds. Smoothing is time based, so a fast and a slow source feel
 * the same: `smooth` 0.5 halves the gap in about 60 ms.
 */
export function shapeValue(
  shape: Shape,
  value: number,
  key: string,
  now: number = Date.now(),
  evaluate?: (text: string, v: number) => number
): number {
  const out = curveAt(shape, partOf(shape, value), evaluate)
  // Nothing to send, and nothing to smooth toward: a NaN kept here would
  // stick to every value after it.
  if (!Number.isFinite(out)) return out
  if (!(shape.smooth > 0) || shape.asSwitch) {
    smoothed.delete(key)
    return out
  }
  const last = smoothed.get(key)
  if (!last) {
    smoothed.set(key, { value: out, at: now })
    return out
  }
  const halfLife = 120 * shape.smooth * shape.smooth + 4
  const dt = Math.max(0, now - last.at)
  const keep = Math.pow(0.5, dt / halfLife)
  const next = last.value * keep + out * (1 - keep)
  smoothed.set(key, { value: next, at: now })
  return next
}

export function forgetSmoothing(key: string) {
  smoothed.delete(key)
}

/**
 * Whether a smoothed cable has reached where `value` is taking it, so
 * nothing more needs sending until the source moves again.
 */
export function settled(
  shape: Shape,
  value: number,
  key: string,
  evaluate?: (text: string, v: number) => number
): boolean {
  const last = smoothed.get(key)
  if (!last || !(shape.smooth > 0) || shape.asSwitch) return true
  const target = curveAt(shape, partOf(shape, value), evaluate)
  const span = Math.abs(shape.outMax - shape.outMin) || 1
  return Math.abs(last.value - target) <= span * 0.002
}
