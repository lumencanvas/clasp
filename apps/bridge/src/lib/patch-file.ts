// The patch file: one readable JSON manifest of a board. Devices with their
// settings, jacks, cables with their shaping, and any older signal routes.
// Live state (values, status) is never stored, and neither are secrets:
// passwords and codes are left out and asked for again.

import type { Connection, SignalRoute } from './types'
import type { DeviceJacks, Side } from './patch-model'
import { readDevice, readJacks, readRoute } from './patch-check'
import { hadWrites, localOptionsGiven, withoutDeviceSecrets } from './industrial-check'
import { isIndustrial } from './patch-model'

export const PATCH_VERSION = 1

const SECRET_KEYS = ['password', 'token', 'authToken', 'tokenFileContent'] as const
const LIVE_KEYS = ['status', 'error', 'routerConnected', 'routerError', 'connectedRouterId', 'routerId'] as const

export interface PatchFile {
  patch: number
  app: string
  saved: string
  devices: Partial<Connection>[]
  extras: { id: string; side: Side }[]
  names: Record<string, string>
  jacks: Record<string, DeviceJacks>
  /** The rails each device was put on (absent in older files). */
  sides?: Record<string, Side[]>
  /** Devices left out on reading: not ones a person can add here. */
  refused?: number
  /** Industrial devices whose writes the file had on: reading turns them off. */
  writesOff?: string[]
  /** Options a file never sets, by device: `Bay: files_to`. */
  leftOut?: string[]
  cables: SignalRoute[]
  routes: SignalRoute[]
}

export function toPatchFile(opts: {
  app: string
  connections: Connection[]
  extras: { id: string; side: Side }[]
  names: Record<string, string>
  jacks: Record<string, DeviceJacks>
  sides?: Record<string, Side[]>
  routes: SignalRoute[]
}): PatchFile {
  const devices = opts.connections.map((c) => {
    const copy: Record<string, unknown> = { ...c }
    for (const k of [...SECRET_KEYS, ...LIVE_KEYS]) delete copy[k]
    return withoutDeviceSecrets(copy as Partial<Connection>)
  })
  const ids = new Set([...devices.map((d) => d.id!), ...opts.extras.map((e) => e.id)])
  const jacks: Record<string, DeviceJacks> = {}
  for (const [id, j] of Object.entries(opts.jacks)) if (ids.has(id)) jacks[id] = j
  const sides: Record<string, Side[]> = {}
  for (const [id, s] of Object.entries(opts.sides ?? {})) if (ids.has(id)) sides[id] = s
  return {
    patch: PATCH_VERSION,
    app: opts.app,
    saved: new Date().toISOString(),
    devices,
    extras: opts.extras,
    names: opts.names,
    jacks,
    sides,
    cables: opts.routes.filter((r) => r.jacks),
    routes: opts.routes.filter((r) => !r.jacks),
  }
}

/** Read a patch file, or say plainly why it is not one. */
export function parsePatchFile(text: string): PatchFile | { error: string } {
  let data: any
  try {
    data = JSON.parse(text)
  } catch {
    return { error: 'This file is not JSON.' }
  }
  if (!data || typeof data !== 'object' || typeof data.patch !== 'number') {
    return { error: 'This is not a CLASP Bridge patch file.' }
  }
  if (data.patch > PATCH_VERSION) {
    return { error: `This patch file is from a newer Bridge (format ${data.patch}). Update the Bridge to open it.` }
  }
  const list = (v: unknown) => (Array.isArray(v) ? v : [])
  const kept = <T>(v: unknown, read: (x: unknown) => T | null) =>
    list(v).map(read).filter((x): x is T => x !== null)
  const devices = kept(data.devices, readDevice)
  const refused = list(data.devices).length - devices.length
  const writesOff = list(data.devices)
    .filter((d: any) => hadWrites(d) && devices.some((k) => k.id === d.id && isIndustrial(k.protocol)))
    .map((d: any) => devices.find((k) => k.id === d.id)!.name as string)
  const leftOut = list(data.devices).flatMap((d: any) => {
    const kept = devices.find((k) => k.id === d?.id && isIndustrial(k.protocol))
    return kept ? localOptionsGiven(d).map((k) => `${kept.name}: ${k}`) : []
  })
  return {
    patch: data.patch,
    app: String(data.app ?? ''),
    saved: String(data.saved ?? ''),
    devices,
    refused,
    ...(writesOff.length ? { writesOff } : {}),
    ...(leftOut.length ? { leftOut } : {}),
    extras: list(data.extras).filter((e: any) => e && typeof e.id === 'string' && (e.side === 'in' || e.side === 'out')),
    names: readNames(data.names),
    jacks: readJacks(data.jacks),
    sides: readSides(data.sides),
    cables: kept(data.cables, readRoute),
    routes: kept(data.routes, readRoute),
  }
}

function readNames(v: unknown): Record<string, string> {
  const out: Record<string, string> = {}
  if (!v || typeof v !== 'object') return out
  for (const [id, name] of Object.entries(v as Record<string, unknown>)) {
    if (typeof name === 'string' && id !== '__proto__') out[id] = name
  }
  return out
}

function readSides(v: unknown): Record<string, Side[]> {
  const out: Record<string, Side[]> = {}
  if (!v || typeof v !== 'object') return out
  for (const [id, s] of Object.entries(v as Record<string, unknown>)) {
    if (Array.isArray(s)) out[id] = s.filter((x): x is Side => x === 'in' || x === 'out')
  }
  return out
}

/** Which settings a device needs again, because the file left them out. */
export function missingSecrets(d: Partial<Connection>): string[] {
  const out: string[] = []
  if (d.authEnabled && d.protocol === 'mqtt') out.push('MQTT password')
  const host = String(d.host ?? '127.0.0.1')
  if ((d.protocol || d.type) === 'http' && d.mode !== 'client' && !['127.0.0.1', 'localhost', '::1'].includes(host)) out.push('HTTP token')
  if (isIndustrial(d.protocol || d.type) && d.device?.username && !d.device.password) out.push('password')
  return out
}
