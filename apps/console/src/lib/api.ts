// Talking to the console's API. Every change carries the header the server
// requires, so a page on another site cannot make one.

export class ApiError extends Error {
  constructor(public status: number, message: string) {
    super(message)
  }
}

async function call<T>(method: string, path: string, body?: unknown): Promise<T> {
  const response = await fetch(`/api${path}`, {
    method,
    credentials: 'same-origin',
    headers: {
      'x-clasp-console': '1',
      ...(body === undefined ? {} : { 'content-type': 'application/json' }),
    },
    body: body === undefined ? undefined : JSON.stringify(body),
  })
  if (response.status === 401 && path !== '/state' && path !== '/login') {
    window.dispatchEvent(new CustomEvent('clasp:signed-out'))
  }
  const text = await response.text()
  const data = text ? JSON.parse(text) : undefined
  if (!response.ok) {
    throw new ApiError(response.status, data?.error ?? `The console answered ${response.status}.`)
  }
  return data as T
}

export const api = {
  get: <T>(path: string) => call<T>('GET', path),
  post: <T>(path: string, body: unknown = {}) => call<T>('POST', path, body),
  patch: <T>(path: string, body: unknown) => call<T>('PATCH', path, body),
  del: <T>(path: string) => call<T>('DELETE', path),
}

export type Role = 'viewer' | 'operator' | 'admin'

export interface Me { name: string; role: Role; must_change: boolean }

export interface ConsoleState {
  setup: boolean
  setup_name: string | null
  me: Me | null
  product: string
  version: string
  password_min: number
  password_max: number
}

export interface Note { level: 'warn' | 'info'; title: string; detail: string }

export interface Sample { at: number; sessions: number; subscriptions: number; params: number }

export interface Overview {
  name: string
  pod_id: string
  security: string
  sessions: number
  max_sessions: number
  subscriptions: number
  params: number
  signals: number
  clustered: boolean
  history: Sample[]
  product: string
  version: string
  notes: Note[]
}

export interface Session {
  id: string
  name: string
  features: string[]
  subject: string | null
  authenticated: boolean
  scopes: string[]
  transport: string | null
  address: string | null
  connected_s: number
  idle_s: number
  subscriptions: number
  dropped: number
  token_expires_at: number | null
  internal: boolean
}

export interface SessionDetail extends Session {
  subscription_list: { id: number; pattern: string; types: string[] }[]
}

export type Value = null | boolean | number | string | Value[] | { [key: string]: Value }

export interface Param {
  address: string
  value: Value
  revision: number
  writer: string
  written_at: number
  lock_holder: string | null
}

export interface HostInfo {
  product: string
  version: string
  listeners: { name: string; protocol: string; address: string; protected_by: string }[]
  features: { name: string; description: string; compiled: boolean; enabled: boolean; flag: string | null }[]
  settings: { section: string; label: string; flag: string; value: string; changed: boolean }[]
  command_line: string | null
  notes: Note[]
}

export interface Person {
  name: string
  role: Role
  ready: boolean
  must_change: boolean
  locked: boolean
  failed: number
  created_at: number
  you: boolean
}

export interface AuditEntry {
  at: number
  actor: string
  action: string
  target: string
  detail?: string
  ip?: string
}
