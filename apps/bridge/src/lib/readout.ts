// Readouts in real units: what a jack shows next to its name.

export function readout(value: unknown, unit = ''): string {
  if (value === undefined) return '--'
  if (value === null) return 'null'
  if (typeof value === 'boolean') return value ? 'on' : 'off'
  if (typeof value === 'number') return number(value) + unit
  if (typeof value === 'string') return value.length > 8 ? `${value.slice(0, 7)}...` : value
  if (Array.isArray(value)) return value.slice(0, 2).map((v) => (typeof v === 'number' ? number(v) : '?')).join(',')
  if (typeof value === 'object') {
    const v = value as Record<string, unknown>
    if (typeof v.velocity === 'number') return v.on === false ? 'off' : String(v.velocity)
    return '{..}'
  }
  return String(value)
}

function number(n: number): string {
  if (!Number.isFinite(n)) return String(n)
  const a = Math.abs(n)
  if (a >= 1000) return String(Math.round(n))
  if (a >= 100) return n.toFixed(0)
  if (a >= 10) return n.toFixed(1)
  if (Number.isInteger(n)) return String(n)
  return n.toFixed(2)
}

/** A number from what a signal carries, for meters. */
export function numeric(value: unknown): number | null {
  if (typeof value === 'number' && Number.isFinite(value)) return value
  if (typeof value === 'boolean') return value ? 1 : 0
  if (value && typeof value === 'object' && typeof (value as any).velocity === 'number') {
    return (value as any).on === false ? 0 : (value as any).velocity
  }
  return null
}
