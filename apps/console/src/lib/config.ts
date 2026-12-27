// The host's settings as the console edits them (crates/clasp-console/src/
// config_host.rs, and the relay's deploy/relay/src/managed/view.rs).

export type Kind = 'switch' | 'one' | 'many'
export type Source = 'console' | 'command line' | 'environment' | 'default' | 'not set'
export type Value = boolean | string | string[] | null

export interface ConfigSetting {
  flag: string
  kind: Kind
  help: string
  default: string | null
  choices: string[]
  value_name: string | null
  env: string | null
  secret: boolean
  risky: boolean
  /** Why the console does not change it. */
  fixed: string | null
  section: string
  label: string
  /** Null for a secret. */
  value: Value
  set: boolean
  source: Source
  /** Held in the console, over the command line. */
  in_console: boolean
  /** Saved in the console but not in force (safe mode, or it did not start). */
  saved?: string
}

export interface Trial {
  by: string
  at: number
  keep_within: number | null
  keep_by: number | null
  started: boolean
  /** This relay runs on it now. */
  running: boolean
  changed: string[]
}

export interface Failed { by: string; at: number; error: string; changed: string[] }

export interface ConfigView {
  /** When this relay process started, in milliseconds: a restart changes it. */
  started_at: number
  can_restart: boolean
  safe_mode: boolean
  notes: string[]
  trial: Trial | null
  failed: Failed | null
  settings: ConfigSetting[]
}

export interface ConfigBody { editable: boolean; keep_within: number; view: ConfigView | null }

export interface Checked {
  errors: string[]
  warnings: string[]
  command_line: string
  compose: string
  systemd: string
  risky: string[]
  secret: string[]
}

export interface Outcome { restarting: boolean; note: string | null }

/** A change to one setting, as the server reads it. */
export type Change = { set: Value } | 'reset'

/** Whether two values are the same setting. */
export function same(a: Value, b: Value): boolean {
  return JSON.stringify(a ?? null) === JSON.stringify(b ?? null)
}

/** A value for the eye. */
export function shown(s: ConfigSetting, v: Value = s.value): string {
  if (s.secret) return s.set ? 'set (hidden)' : 'not set'
  if (s.kind === 'switch') return v ? 'on' : 'off'
  if (Array.isArray(v)) return v.length ? v.join(', ') : 'none'
  return v === null || v === '' ? 'not set' : String(v)
}

/** Where a value comes from, in words. */
export const sourceWords: Record<Source, string> = {
  console: 'set here',
  'command line': 'command line',
  environment: 'environment',
  default: 'default',
  'not set': 'not set',
}
