// What a patch file or a DefraDB snapshot may set on an industrial device
// (patch-check.ts reads the rest). A file can come from anyone, so it never
// turns writes on: a PLC is written only once a person here turns its
// writes on. Its points and the gateway's own options are kept in the
// shapes the gateway reads, less secrets.

import type { Connection } from './types'
import type { PointConfig } from './points'

const isText = (v: unknown): v is string => typeof v === 'string' && v.length <= 4096
const isNumber = (v: unknown): v is number => typeof v === 'number' && Number.isFinite(v)
const isObject = (v: unknown): v is Record<string, any> => !!v && typeof v === 'object' && !Array.isArray(v)
const isPair = (v: unknown): v is [number, number] => Array.isArray(v) && v.length === 2 && v.every(isNumber)

/** The gateway options that are secrets: never saved, never read. */
export const DEVICE_SECRETS = ['password'] as const

/**
 * Gateway options a file never sets. Whom to trust and where certificates
 * live are this computer's to say: a file that trusted any server would
 * have the password typed here go to a server nobody checked. The
 * namespace, points, poll interval and writes have fields of their own,
 * which a file sets only through those.
 */
const NOT_FROM_FILES = ['trust', 'trust_clients', 'pki_dir', 'tls_ca', 'namespace', 'points', 'interval_ms', 'writes']

/**
 * Gateway options a file never sets that a person here enters again:
 * files on this computer (where an IED's files are saved, a capture to
 * play) and commands put on a bus (CANopen's NMT start and SYNC), which a
 * file from anyone must not turn on with writes off.
 */
export const LOCAL_OPTIONS = ['files', 'files_to', 'capture', 'start', 'sync_ms'] as const

const POINT_TEXT = ['address', 'type', 'order', 'unit', 'access', 'group', 'description'] as const
const POINT_NUMBERS = ['length', 'arm'] as const
const MOST_POINTS = 10000

function readPoint(p: unknown): PointConfig | null {
  if (!isObject(p) || !isText(p.name) || !p.name || !isText(p.source)) return null
  const out: Record<string, unknown> = { name: p.name, source: p.source }
  for (const k of POINT_TEXT) if (isText(p[k])) out[k] = p[k]
  for (const k of POINT_NUMBERS) if (isNumber(p[k])) out[k] = p[k]
  if (isNumber(p.deadband) || isText(p.deadband)) out.deadband = p.deadband
  if (isPair(p.range)) out.range = p.range
  if (isObject(p.scale)) {
    const s = p.scale
    if (isPair(s.raw) && isPair(s.eng)) out.scale = { raw: s.raw, eng: s.eng }
    else {
      const scale: Record<string, number> = {}
      if (isNumber(s.gain)) scale.gain = s.gain
      if (isNumber(s.offset)) scale.offset = s.offset
      if (Object.keys(scale).length) out.scale = scale
    }
  }
  return out as unknown as PointConfig
}

/** The gateway's own options: plain values and lists of text, less secrets. */
function readOptions(v: unknown): Record<string, unknown> {
  const out: Record<string, unknown> = {}
  if (!isObject(v)) return out
  for (const [k, value] of Object.entries(v)) {
    if (
      k === '__proto__' ||
      (DEVICE_SECRETS as readonly string[]).includes(k) ||
      NOT_FROM_FILES.includes(k) ||
      (LOCAL_OPTIONS as readonly string[]).includes(k)
    )
      continue
    if (isText(value) || isNumber(value) || typeof value === 'boolean') out[k] = value
    else if (Array.isArray(value) && value.every(isText)) out[k] = value
    else if (isObject(value) && Object.values(value).every(isNumber)) out[k] = { ...value }
  }
  return out
}

/** The industrial settings of device `d` from a file, into `out`. */
export function readIndustrial(d: Record<string, any>, out: Record<string, unknown>) {
  if (Array.isArray(d.points)) {
    out.points = d.points.slice(0, MOST_POINTS).map(readPoint).filter((p: PointConfig | null) => p !== null)
  }
  if (isNumber(d.intervalMs) && d.intervalMs > 0) out.intervalMs = d.intervalMs
  if (d.device !== undefined) out.device = readOptions(d.device)
  out.writes = false
}

/** The options of `LOCAL_OPTIONS` the file gave `d`, which reading left out. */
export function localOptionsGiven(d: unknown): string[] {
  if (!isObject(d) || !isObject(d.device)) return []
  return LOCAL_OPTIONS.filter((k) => d.device[k] !== undefined && d.device[k] !== false && d.device[k] !== '')
}

/** Whether the file had writes on for `d`, which reading turned off. */
export function hadWrites(d: unknown): boolean {
  return isObject(d) && d.writes === true
}

/** `c` without the secrets among its gateway options, for a file. */
export function withoutDeviceSecrets(c: Partial<Connection>): Partial<Connection> {
  if (!isObject(c.device)) return c
  const device = { ...c.device }
  for (const k of DEVICE_SECRETS) delete device[k]
  return { ...c, device }
}
