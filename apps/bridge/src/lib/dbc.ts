// A DBC file's signals as CAN points, as clasp-industrial makes them when
// no points are listed (crates/clasp-industrial/src/can/dbc.rs): each
// signal named after its message and itself, at message/signal, with its
// unit and range.

import { pointName } from './browse'
import type { PointConfig } from './points'

const MESSAGE = /^BO_\s+(\d+)\s+(\w+)\s*:\s*(\d+)/
const SIGNAL = /^SG_\s+(\w+)(?:\s+(?:M|m\d+M?))?\s*:\s*\d+\|\d+@[01][+-]\s*\(([^,)]+),([^)]+)\)\s*\[([^|\]]+)\|([^\]]+)\]\s*"([^"]*)"/

/** Whether `text` reads as a DBC file. */
export function isDbc(text: string): boolean {
  return /^\s*BO_\s+\d+\s+\w+\s*:/m.test(text)
}

/** The points of a DBC file, read only; throws if it has no signals. */
export function dbcPoints(text: string): PointConfig[] {
  const taken = new Set<string>()
  const points: PointConfig[] = []
  let message = ''
  let folder = ''
  for (const raw of text.split(/\r?\n/)) {
    const line = raw.trim()
    const m = MESSAGE.exec(line)
    if (m) {
      // VECTOR__INDEPENDENT_SIG_MSG holds signals of no frame.
      message = Number(m[1]) === 0xc0000000 ? '' : m[2]
      folder = pointName(message, new Set())
      continue
    }
    const s = SIGNAL.exec(line)
    if (!s || !message) continue
    const [, signal, , , min, max, unit] = s
    const lo = Number(min)
    const hi = Number(max)
    const name = pointName(`${message}_${signal}`, taken)
    points.push({
      name,
      address: `${folder}/${pointName(signal, new Set())}`,
      source: `${message}.${signal}`,
      ...(unit ? { unit } : {}),
      ...(Number.isFinite(lo) && Number.isFinite(hi) && lo < hi ? { range: [lo, hi] as [number, number] } : {}),
    })
  }
  if (!points.length) throw new Error('the DBC file has no signals')
  return points
}

/** New points from a DBC file, keeping what was set on the ones there already. */
export function mergeDbcPoints(current: PointConfig[], fresh: PointConfig[]): PointConfig[] {
  const by = new Map(current.map((p) => [p.source, p]))
  return fresh.map((p) => {
    const was = by.get(p.source)
    return was ? { ...p, ...was } : p
  })
}

/** The messages a J1939 gateway reads by itself, not from a DBC file. */
const OWN = /^(dm1|dm2|vin|nodes)(\s|$)/i

/**
 * A J1939 DBC file's signals as points, keeping the points of the
 * messages the gateway reads by itself, and the active trouble codes
 * (DM1) if none of those was there.
 */
export function j1939DbcPoints(text: string, current: PointConfig[]): PointConfig[] {
  const own = current.filter((p) => OWN.test(p.source.trim()))
  if (!own.some((p) => /^dm1(\s|$)/i.test(p.source.trim()))) {
    own.unshift({ name: 'dm1', source: 'DM1', address: 'dm1' })
  }
  return mergeDbcPoints(current, [...dbcPoints(text), ...own])
}
