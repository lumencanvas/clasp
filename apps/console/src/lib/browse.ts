// Looking through a device for points (an OPC UA server's nodes, a Logix
// controller's tags): what the relay's POST /api/bridge-browse answers, as
// clasp_industrial::Browsed, and how a variable found becomes a point. The
// Bridge app has the same file (apps/bridge/src/lib/browse.ts): change both
// together.

import type { PointConfig } from './points'

export interface Found {
  /** The point's source: a node id, by namespace URI outside namespace 0; a tag's name. */
  source: string
  name: string
  label?: string
  class: 'folder' | 'object' | 'variable'
  /** It holds more to look through. */
  opens: boolean
  data_type?: string
  /** The type a point of it needs, when its value alone would not say: `string` for a Logix string type of the program's own. */
  kind?: string
  readable: boolean
  writable: boolean
  value?: unknown
  unit?: string
  range?: [number, number]
  description?: string
}

export interface Browsed {
  at: string
  found: Found[]
  /** There were more than the relay returns at once (1000). */
  more: boolean
}

/** Folders and objects first, then variables; the server's own (namespace 0) last in each. */
export function ordered(found: Found[]): Found[] {
  const rank = (f: Found) => (f.class === 'variable' ? 2 : 0) + (/^i=/.test(f.source) ? 1 : 0)
  return found.map((f, i) => ({ f, i })).sort((a, b) => rank(a.f) - rank(b.f) || a.i - b.i).map((x) => x.f)
}

/** A point name for a node: lower case letters, digits, _, - and ., not one taken. */
export function pointName(name: string, taken: Set<string>): string {
  const base =
    name
      .toLowerCase()
      .replace(/[^a-z0-9_.-]+/g, '_')
      .replace(/^[_.-]+|[_.-]+$/g, '')
      .slice(0, 60) || 'point'
  let out = base
  for (let n = 2; taken.has(out); n++) out = `${base}_${n}`
  taken.add(out)
  return out
}

/** The point a variable found becomes: read only (or write only if it cannot be read), with its unit, range and description. */
export function pointFrom(found: Found, taken: Set<string>): PointConfig {
  const p: PointConfig = { name: pointName(found.name, taken), source: found.source }
  if (found.kind) p.type = found.kind
  if (!found.readable && found.writable) p.access = 'write'
  if (found.unit) p.unit = found.unit
  if (found.range) p.range = found.range
  const said = found.description ?? (found.label && found.label !== found.name ? found.label : undefined)
  if (said) p.description = said
  return p
}

/** A value found, short enough for a table cell. */
export function shownValue(v: unknown): string {
  if (v === undefined) return ''
  const text = JSON.stringify(v) ?? String(v)
  return text.length > 40 ? `${text.slice(0, 39)}...` : text
}

/** How a found node may be used, in words. */
export function accessWords(f: Found): string {
  if (f.readable && f.writable) return 'read, write'
  if (f.writable) return 'write'
  return f.readable ? 'read' : 'none'
}
