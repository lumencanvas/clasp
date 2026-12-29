// ETS group address exports as KNX points, as clasp-industrial reads them
// (crates/clasp-industrial/src/ets.rs). The console and the Bridge app have
// the same file: change both together.

import { pointName } from './browse'
import type { PointConfig } from './points'

/** The points of an ETS group address export, or null when the rows are
 * not one. The 1/1 layout has Group name, Address and DatapointType
 * columns; the 3/1 layout Main, Middle and Sub, with rows for the main and
 * middle groups (1/-/- and 1/2/-) whose names become folders. Each group
 * address is a point with its address and datapoint type as the source
 * (1/2/3 DPST-9-1), or the address alone when ETS has no type for it. */
export function etsPoints(rows: Array<string[] & { line?: number }>): PointConfig[] | null {
  const filled = rows.filter((r) => r.some((f) => f.trim()))
  if (!filled.length) return null
  const header = filled[0].map((h) => h.trim().toLowerCase().replace(/ /g, ''))
  const at = (c: string) => header.indexOf(c)
  const dpt = at('datapointtype') >= 0 ? at('datapointtype') : at('dpts')
  const three = at('main') >= 0 && at('middle') >= 0 && at('sub') >= 0
  if (at('address') < 0 || dpt < 0 || (at('groupname') < 0 && !three)) return null
  const taken = new Set<string>()
  const points: PointConfig[] = []
  let main = ''
  let middle = ''
  filled.slice(1).forEach((fields, i) => {
    const get = (c: number) => (c >= 0 ? (fields[c] ?? '').trim() : '')
    const row = fields.line ?? i + 2
    const address = get(at('address'))
    const parts = address.split('/')
    if (parts.length !== 3) throw new Error(`row ${row}: "${address}" is not a group address such as 1/2/3`)
    if (parts[1] === '-') {
      main = get(at('main'))
      middle = ''
      return
    }
    if (parts[2] === '-') {
      middle = get(at('middle'))
      return
    }
    const name = (three ? get(at('sub')) : get(at('groupname'))) || address
    const p: PointConfig = { name: pointName(name, taken), source: address }
    const type = get(dpt).split(',')[0].trim()
    if (type) p.source = `${address} ${type}`
    const folders = three ? [main, middle].filter(Boolean).map((f) => pointName(f, new Set())) : []
    if (folders.length) p.address = `${folders.join('/')}/${p.name}`
    const said = get(at('description'))
    if (said) p.description = said
    points.push(p)
  })
  return points
}
