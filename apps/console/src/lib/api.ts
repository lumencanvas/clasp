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

export type Role = 'viewer' | 'developer' | 'operator' | 'admin'

export interface Me { name: string; role: Role; must_change: boolean; namespaces?: string[] }

export interface ConsoleState {
  setup: boolean
  setup_name: string | null
  me: Me | null
  /** What the person signed in may do (see crates/clasp-console/src/actions.rs). */
  actions: string[]
  product: string
  version: string
  password_min: number
  password_max: number
}

export interface Note { level: 'warn' | 'info'; title: string; detail: string }

export interface Sample {
  at: number
  span: number
  sessions: number
  subscriptions: number
  params: number
  frames_in: number
  frames_out: number
  dropped: number
  queue_max: number
  cpu: number
  rss: number
}

export type Window = '1h' | '24h' | '7d'

export interface Change { at: number; actor: string; action: string; target: string; detail?: string }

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
  since: number
  latest: Sample | null
  transports: Record<string, number>
  slowest: { id: string; name: string; queued: number; dropped: number } | null
  product: string
  version: string
  notes: Note[]
}

export interface Session {
  id: string
  name: string
  features: string[]
  subject: string | null
  /** The label of the console key it connected with. */
  key_label: string | null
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
  frames_in: number
  frames_out: number
  queued: number | null
  queued_bytes: number | null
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
  /** Keys of what this host has turned on, such as `auth` or `journal`. */
  capabilities: string[]
}
export interface Reach { host_name: string | null; addresses: string[] }
export interface HostBody extends HostInfo { reach: Reach }

export interface Person {
  name: string
  role: Role
  ready: boolean
  must_change: boolean
  locked: boolean
  failed: number
  created_at: number
  you: boolean
  /** A developer's namespaces. */
  namespaces: string[]
}

export interface AuditEntry {
  at: number
  actor: string
  action: string
  target: string
  detail?: string
  ip?: string
  /** Chains it to the entry before: unique in the log. */
  hash: string
}

/** What to call a client: its key's label, its token's subject, or its name. */
export function who(s: Pick<Session, 'key_label' | 'subject' | 'name'>): string {
  return s.key_label ?? s.subject ?? s.name
}
