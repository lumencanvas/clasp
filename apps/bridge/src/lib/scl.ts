// Points from an IED's SCL file, which the bridge service reads as the
// IEC 61850 gateway does (crates/clasp-industrial/src/iec61850/scl.rs), or
// the GOOSE gateway (goose/scl.rs).

import type { PointConfig } from './points'

/**
 * The file's points, keeping what was set on the ones there already, then
 * the points the file does not have (a setting added by hand, say).
 */
export function mergeSclPoints(current: PointConfig[], fresh: PointConfig[]): PointConfig[] {
  const by = new Map(current.map((p) => [p.source, p]))
  const merged = fresh.map((p) => {
    const was = by.get(p.source)
    return was ? { ...p, ...was } : p
  })
  const from = new Set(fresh.map((p) => p.source))
  const names = new Set(merged.map((p) => p.name))
  const kept = current.filter((p) => !from.has(p.source) && !names.has(p.name))
  return [...merged, ...kept]
}

/** What loading a file did, for the form. */
export function sclSaid(name: string, points: PointConfig[]): string {
  const controls = points.filter((p) => /\[CO\]\s*$/.test(p.source)).length
  const read = points.length - controls
  return `${name ? name + ': ' : ''}${read} point${read === 1 ? '' : 's'} read, ${controls} control${controls === 1 ? '' : 's'}.`
}

/**
 * The device's options with the IED's addressing from its SCL file
 * (selectors, AP title, AE qualifier) where the device gives none.
 */
export function addressingFrom(device: Record<string, unknown>, options: Record<string, unknown> | undefined): Record<string, unknown> {
  const next = { ...device }
  for (const [key, value] of Object.entries(options ?? {})) {
    const given = next[key]
    if ((given === undefined || given === '') && typeof value === 'string' && value) next[key] = value
  }
  return next
}

type Stream = Record<string, unknown>

/**
 * GOOSE streams' addresses: the file's, each replaced by one already given
 * for its control block (as the gateway merges them), then those given
 * that the file does not have.
 */
export function mergeGooseStreams(current: unknown, fresh: unknown): Stream[] {
  const list = (v: unknown): Stream[] =>
    Array.isArray(v) ? v.filter((s): s is Stream => !!s && typeof s === 'object' && typeof (s as Stream).gocb === 'string') : []
  const given = list(current)
  const from = list(fresh)
  const by = new Map(given.map((s) => [String(s.gocb), s]))
  const merged = from.map((s) => by.get(String(s.gocb)) ?? s)
  const have = new Set(from.map((s) => String(s.gocb)))
  return [...merged, ...given.filter((s) => !have.has(String(s.gocb)))]
}
