// Points from an IED's SCL file, which the bridge service reads as the
// IEC 61850 gateway does (crates/clasp-industrial/src/iec61850/scl.rs).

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
