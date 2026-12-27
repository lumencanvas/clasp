// Points of an industrial bridge (Modbus, OPC UA): the shape clasp-industrial
// reads, and CSV in and out, with the same columns as its points_csv.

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

export const TYPES = ['bool', 'int16', 'uint16', 'int32', 'uint32', 'int64', 'uint64', 'float32', 'float64', 'bcd16', 'bcd32', 'string']
export const ORDERS = ['ABCD', 'CDAB', 'BADC', 'DCBA']
export const ACCESS = ['read', 'write', 'readwrite']

export const COLUMNS = ['name', 'source', 'address', 'type', 'length', 'order', 'gain', 'offset', 'deadband', 'unit', 'min', 'max', 'access', 'group', 'arm', 'description']

/** The records of a CSV text, comma or semicolon separated, with quotes. */
function records(text: string): string[][] {
  const first = text.split(/\r?\n/).find((l) => l.trim()) ?? ''
  const sep = (first.match(/;/g)?.length ?? 0) > (first.match(/,/g)?.length ?? 0) ? ';' : ','
  const rows: string[][] = []
  let row: string[] = []
  let field = ''
  let quoted = false
  for (let i = 0; i < text.length; i++) {
    const c = text[i]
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
      field = ''
    } else if (c !== '\r') field += c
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
  if (!rows.length) throw new Error('the CSV is empty')
  const header = rows[0].map((h) => h.trim().toLowerCase())
  const unknown = header.find((h) => h && !COLUMNS.includes(h))
  if (unknown) throw new Error(`column "${unknown}" is not one of ${COLUMNS.join(', ')}`)
  for (const needed of ['name', 'source']) if (!header.includes(needed)) throw new Error(`the CSV needs a "${needed}" column`)
  const points: PointConfig[] = []
  rows.slice(1).forEach((fields, i) => {
    if (fields[0]?.trim().startsWith('#')) return
    const row = i + 2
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
    text('access')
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
    points.push(p)
  })
  return points
}

function cell(v: unknown): string {
  if (v === undefined || v === null) return ''
  const s = String(v)
  return /[",;\n]/.test(s) ? `"${s.replace(/"/g, '""')}"` : s
}

/** The points as CSV, with only the columns any of them uses. */
export function pointsToCsv(points: PointConfig[]): string {
  const rows = points.map((p) => {
    const scale = p.scale && 'gain' in p.scale ? p.scale : undefined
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
