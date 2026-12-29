// Points of an industrial bridge (Modbus, OPC UA, S7, Logix): the shape
// clasp-industrial reads, and CSV in and out, with the same columns as its
// points_csv. A TIA Portal tag table, a Studio 5000 tag export and an ETS group
// address export (ets.ts) read as points too, as they do there. The Bridge app has the same file
// (apps/bridge/src/lib/points.ts): change both together.

import { pointName } from './browse'
import { etsPoints } from './ets'

export interface PointConfig {
  name: string
  source: string
  address?: string
  type?: string
  length?: number
  order?: string
  scale?: { gain?: number; offset?: number } | { raw: [number, number]; eng: [number, number] }
  deadband?: number | string
  unit?: string
  range?: [number, number]
  access?: string
  group?: string
  arm?: number
  description?: string
}

export const TYPES = ['bool', 'int8', 'uint8', 'int16', 'uint16', 'int32', 'uint32', 'int64', 'uint64', 'float32', 'float64', 'bcd16', 'bcd32', 'string']
export const ORDERS = ['ABCD', 'CDAB', 'BADC', 'DCBA']
export const ACCESS = ['read', 'write', 'readwrite']

/**
 * `access` as the gateway reads it, one of ACCESS ('' for read), or as
 * given when it is not one: `rw`, `RW`, `read-write` are readwrite; `ro`,
 * `r` read; `w`, `wo` write.
 */
export function accessOf(access: string | undefined): string {
  const a = String(access ?? '').trim().toLowerCase()
  if (['readwrite', 'rw', 'read-write', 'read_write'].includes(a)) return 'readwrite'
  if (['write', 'w', 'wo', 'writeonly'].includes(a)) return 'write'
  if (['', 'read', 'r', 'ro', 'readonly'].includes(a)) return ''
  return String(access)
}

type Row = string[] & { line?: number }

export const COLUMNS = ['name', 'source', 'address', 'type', 'length', 'order', 'gain', 'offset', 'deadband', 'unit', 'min', 'max', 'access', 'group', 'arm', 'description']

/** The records of a CSV text, separated by commas, semicolons or tabs
 * (whichever the first row has most; commas on a tie, or as an Excel
 * `sep=` first line says), with quotes. Each knows its line. */
function records(input: string): Row[] {
  let text = input.replace(/\r\n?/g, '\n')
  let sep: string | undefined
  const said = /^\s*sep=(.)\s*\n/i.exec(text)
  if (said) {
    sep = said[1]
    text = text.slice(said[0].length)
  }
  let line = said ? 2 : 1
  const first = text.split('\n').find((l) => l.trim() && !l.trim().startsWith('#')) ?? ''
  const count = (c: string) => first.split(c).length - 1
  sep ??= ['\t', ';', ','].reduce((best, c) => (count(c) >= count(best) ? c : best))
  const rows: Row[] = []
  let row: Row = []
  row.line = line
  let field = ''
  let quoted = false
  for (let i = 0; i < text.length; i++) {
    const c = text[i]
    if (c === '\n') line++
    if (quoted) {
      if (c === '"' && text[i + 1] === '"') {
        field += '"'
        i++
      } else if (c === '"') quoted = false
      else field += c
    } else if (c === '"' && !field.trim()) {
      field = ''
      quoted = true
    } else if (c === sep) {
      row.push(field)
      field = ''
    } else if (c === '\n') {
      row.push(field)
      rows.push(row)
      row = []
      row.line = line
      field = ''
    } else field += c
  }
  if (quoted) throw new Error('a quote is not closed')
  if (field || row.length) {
    row.push(field)
    rows.push(row)
  }
  return rows.filter((r) => r.some((f) => f.trim()))
}

/** Points from CSV text whose first row names the columns. */
export function pointsFromCsv(text: string): PointConfig[] {
  const rows = records(text.replace(/^\uFEFF/, ''))
  // Comments above the header.
  while (rows.length && rows[0][0]?.trim().startsWith('#')) rows.shift()
  if (!rows.length) throw new Error('the CSV is empty')
  const exported = studioPoints(rows)
  if (exported) return exported
  const knx = etsPoints(rows)
  if (knx) return knx
  const tia = tiaColumns(rows[0].map((h) => h.trim().toLowerCase()))
  const header = tia ?? rows[0].map((h) => h.trim().toLowerCase())
  const unknown = header.find((h) => h && !COLUMNS.includes(h))
  if (unknown) throw new Error(`column "${unknown}" is not one of ${COLUMNS.join(', ')}`)
  for (const needed of ['name', 'source']) if (!header.includes(needed)) throw new Error(`the CSV needs a "${needed}" column`)
  const points: PointConfig[] = []
  rows.slice(1).forEach((fields, i) => {
    if (fields[0]?.trim().startsWith('#')) return
    const row = fields.line ?? i + 2
    const get = (c: string) => {
      const at = header.indexOf(c)
      const v = at >= 0 ? (fields[at] ?? '').trim() : ''
      return v || undefined
    }
    const num = (c: string) => {
      const v = get(c)
      if (v === undefined) return undefined
      const n = Number(v)
      if (!Number.isFinite(n)) throw new Error(`row ${row}: ${c} "${v}" is not a number`)
      return n
    }
    const name = get('name')
    const source = get('source')
    if (!name) throw new Error(`row ${row}: no name`)
    if (!source) throw new Error(`row ${row}: no source`)
    const p: PointConfig = { name, source }
    const text = (c: keyof PointConfig, col = c as string) => {
      const v = get(col)
      if (v !== undefined) (p as unknown as Record<string, unknown>)[c] = v
    }
    text('address')
    text('type')
    text('order')
    text('unit')
    const access = get('access')
    if (access !== undefined && accessOf(access)) p.access = accessOf(access)
    text('group')
    text('description')
    const length = num('length')
    if (length !== undefined) p.length = length
    const gain = num('gain')
    const offset = num('offset')
    if (gain !== undefined || offset !== undefined) p.scale = { gain: gain ?? 1, offset: offset ?? 0 }
    const min = num('min')
    const max = num('max')
    if ((min === undefined) !== (max === undefined)) throw new Error(`row ${row}: give both min and max, or neither`)
    if (min !== undefined && max !== undefined) p.range = [min, max]
    const deadband = get('deadband')
    if (deadband !== undefined) p.deadband = Number.isFinite(Number(deadband)) ? Number(deadband) : deadband
    const arm = num('arm')
    if (arm !== undefined) p.arm = arm
    if (tia) tidy(p)
    points.push(p)
  })
  return points
}

/** The points of a Studio 5000 tag export (remark rows, a version row,
 * then TYPE, SCOPE, NAME, DESCRIPTION, DATATYPE, ...), or null when the
 * rows are not one: each TAG of a value and each ALIAS, named after the
 * tag (its program's in front), with the tag's name as its source.
 * Structures, arrays and tags with no External Access are left out. Row
 * numbers in errors count from the first row, as the gateway's do. */
function studioPoints(rows: string[][]): PointConfig[] | null {
  const preamble = (r: string[]) =>
    r[0]?.trim().toLowerCase() === 'remark' || (r.slice(1).every((f) => !f.trim()) && r[0]?.trim() !== '' && Number.isFinite(Number(r[0])))
  const start = rows.findIndex((r) => !preamble(r))
  if (start < 0) return null
  const header = rows[start].map((h) => h.trim().toLowerCase())
  const at = (c: string) => header.indexOf(c)
  if ([at('type'), at('scope'), at('name'), at('datatype')].some((i) => i < 0)) return null
  const taken = new Set<string>()
  const points: PointConfig[] = []
  rows.slice(start + 1).forEach((fields, i) => {
    const get = (c: string) => (at(c) >= 0 ? (fields[at(c)] ?? '').trim() : '')
    const kind = get('type').toUpperCase()
    if (kind !== 'TAG' && kind !== 'ALIAS') return
    const tag = get('name')
    if (!tag) throw new Error(`row ${start + i + 2}: a tag with no name`)
    if (/externalaccess:=none/.test(get('attributes').replace(/\s+/g, '').toLowerCase())) return
    const dataType = get('datatype').toLowerCase()
    let type: string | undefined
    if (dataType === 'string' || (kind === 'ALIAS' && !dataType)) type = undefined
    else if (dataType === 'bool') type = 'bool'
    else if (IEC[dataType]) type = IEC[dataType]
    else return
    const scope = get('scope')
    const p: PointConfig = {
      name: pointName(scope ? `${scope}.${tag}` : tag, taken),
      source: scope ? `Program:${scope}.${tag}` : tag,
    }
    if (type) p.type = type
    const said = get('description').replace(/\$N/gi, ' ').trim()
    if (said) p.description = said
    points.push(p)
  })
  return points
}

/** A TIA Portal tag table's header as the columns read (the rest left
 * empty), or null when it is not one: Name, Data Type, Logical Address (or
 * Address, when copied from the editor) and Comment, in English or German. */
function tiaColumns(header: string[]): string[] | null {
  const has = (names: string[]) => header.some((h) => names.includes(h))
  const isTia = has(['name']) && has(['data type', 'datentyp']) && has(['logical address', 'logische adresse', 'address', 'adresse']) && !has(['source'])
  if (!isTia) return null
  const as: Record<string, string> = {
    name: 'name',
    'data type': 'type',
    datentyp: 'type',
    'logical address': 'source',
    'logische adresse': 'source',
    address: 'source',
    adresse: 'source',
    comment: 'description',
    kommentar: 'description',
  }
  return header.map((h) => as[h] ?? '')
}

/** A point from a tag table as the gateway takes it: a name of letters,
 * digits, _, - and ., and an S7 data type as one of the gateway's. */
function tidy(p: PointConfig) {
  p.name = p.name.replace(/[^A-Za-z0-9_.-]/g, '_')
  const type = p.type?.toLowerCase()
  if (type === undefined) return
  const sized = /^string\[\s*(\d+)\s*\]$/.exec(type)
  if (sized) {
    p.type = 'string'
    p.length = Number(sized[1])
  } else if (type === 'string') {
    p.type = 'string'
    p.length ??= 254
  } else if (['timer', 'counter', 's5time'].includes(type)) p.type = 'uint16'
  else if (type === 'time') p.type = 'int32'
  else if (type === 'char') p.type = 'uint8'
  else p.type = IEC[type] ?? type
}

/** IEC 61131 type names as the gateway's own. */
const IEC: Record<string, string> = {
  sint: 'int8',
  usint: 'uint8',
  byte: 'uint8',
  int: 'int16',
  uint: 'uint16',
  word: 'uint16',
  dint: 'int32',
  udint: 'uint32',
  dword: 'uint32',
  lint: 'int64',
  ulint: 'uint64',
  lword: 'uint64',
  real: 'float32',
  lreal: 'float64',
}

function mapScale(raw: [number, number], eng: [number, number]) {
  const gain = (eng[1] - eng[0]) / (raw[1] - raw[0])
  return Number.isFinite(gain) ? { gain, offset: eng[0] - raw[0] * gain } : undefined
}

function cell(v: unknown): string {
  if (v === undefined || v === null) return ''
  const s = String(v)
  return /[",;\n]/.test(s) ? `"${s.replace(/"/g, '""')}"` : s
}

/** The points as CSV, with only the columns any of them uses. */
export function pointsToCsv(points: PointConfig[]): string {
  const rows = points.map((p) => {
    // A raw to engineering map is a gain and an offset, as the gateway
    // takes it too.
    const scale = !p.scale
      ? undefined
      : 'raw' in p.scale
        ? mapScale(p.scale.raw, p.scale.eng)
        : p.scale
    return {
      name: p.name,
      source: p.source,
      address: p.address,
      type: p.type,
      length: p.length,
      order: p.order,
      gain: scale?.gain,
      offset: scale?.offset,
      deadband: p.deadband,
      unit: p.unit,
      min: p.range?.[0],
      max: p.range?.[1],
      access: p.access,
      group: p.group,
      arm: p.arm,
      description: p.description,
    } as Record<string, unknown>
  })
  const used = COLUMNS.filter((c) => c === 'name' || c === 'source' || rows.some((r) => r[c] !== undefined && r[c] !== ''))
  return [used.join(','), ...rows.map((r) => used.map((c) => cell(r[c])).join(','))].join('\n') + '\n'
}

/** The point a check's message names, if any. */
export function namedPoint(message: string): string | null {
  return message.match(/point "([^"]+)"/)?.[1] ?? null
}
