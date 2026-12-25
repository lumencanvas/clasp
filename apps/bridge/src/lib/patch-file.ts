// The patch file: one readable JSON manifest of a board. Devices with their
// settings, jacks, cables with their shaping, and any older signal routes.
// Live state (values, status) is never stored, and neither are secrets:
// passwords and codes are left out and asked for again.

import type { Connection, SignalRoute } from './types'
import type { DeviceJacks, Side } from './patch-model'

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
  cables: SignalRoute[]
  routes: SignalRoute[]
}

export function toPatchFile(opts: {
  app: string
  connections: Connection[]
  extras: { id: string; side: Side }[]
  names: Record<string, string>
  jacks: Record<string, DeviceJacks>
  routes: SignalRoute[]
}): PatchFile {
  const devices = opts.connections.map((c) => {
    const copy: Record<string, unknown> = { ...c }
    for (const k of [...SECRET_KEYS, ...LIVE_KEYS]) delete copy[k]
    return copy as Partial<Connection>
  })
  const ids = new Set([...devices.map((d) => d.id!), ...opts.extras.map((e) => e.id)])
  const jacks: Record<string, DeviceJacks> = {}
  for (const [id, j] of Object.entries(opts.jacks)) if (ids.has(id)) jacks[id] = j
  return {
    patch: PATCH_VERSION,
    app: opts.app,
    saved: new Date().toISOString(),
    devices,
    extras: opts.extras,
    names: opts.names,
    jacks,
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
  const devices = list(data.devices).filter((d: any) => d && typeof d.id === 'string' && typeof (d.protocol || d.type) === 'string')
  const routeOk = (r: any) => r && typeof r.id === 'string' && r.source && r.target && r.transform
  return {
    patch: data.patch,
    app: String(data.app ?? ''),
    saved: String(data.saved ?? ''),
    devices,
    extras: list(data.extras).filter((e: any) => e && typeof e.id === 'string' && (e.side === 'in' || e.side === 'out')),
    names: data.names && typeof data.names === 'object' ? data.names : {},
    jacks: data.jacks && typeof data.jacks === 'object' ? data.jacks : {},
    cables: list(data.cables).filter(routeOk),
    routes: list(data.routes).filter(routeOk),
  }
}

/** Which settings a device needs again, because the file left them out. */
export function missingSecrets(d: Partial<Connection>): string[] {
  const out: string[] = []
  if (d.authEnabled && d.protocol === 'mqtt') out.push('MQTT password')
  return out
}
