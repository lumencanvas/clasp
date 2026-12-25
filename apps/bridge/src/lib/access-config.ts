// Access: who may read and write what on the Studio. Kept in the relay's own
// app config shape (deploy/relay/src/app_config.rs), with an id on each
// list entry for the editor, so a file written here is what the relay reads
// and an app config written for a relay (such as the chat app's) opens here.

export type CheckMode = 'all' | 'any'

/** One write check, as the relay names it. */
export interface Check {
  type: CheckType
  lookup?: string
  field?: string
  segment?: string
  lookup_a?: string
  lookup_b?: string
  pattern?: string
  message?: string
  allow_if_missing?: boolean
  allow_null?: boolean
}

export type CheckType =
  | 'segment_equals_session'
  | 'value_field_equals_session'
  | 'state_field_equals_session'
  | 'state_not_null'
  | 'state_null'
  | 'either_state_not_null'
  | 'segment_not_state_field'
  | 'require_value_field'
  | 'reject_unless_path_matches'

export interface WriteRule {
  id: string
  path: string
  mode: CheckMode
  allow_null_write: boolean
  pre_checks: Check[]
  checks: Check[]
}

export type Visible = true | false | 'owner' | 'require_state_not_null'

export interface VisibilityRule {
  id: string
  path?: string
  path_contains?: string
  visible: Visible
  owner_segment?: string
  lookup?: string
  public_sub?: string
  unless_set?: string
}

export interface Redaction {
  id: string
  path: string
  redact_fields: string[]
}

export interface SignInLimits {
  login_max_attempts: number
  login_window_secs: number
  register_max_attempts: number
  register_window_secs: number
}

export interface AccessConfig {
  /** Scopes given to every signed-in user, such as write:/chat/user/{userId}/**. */
  scopes: string[]
  write_rules: WriteRule[]
  snapshot_visibility: VisibilityRule[]
  snapshot_transforms: Redaction[]
  rate_limits: SignInLimits
}

export const DEFAULT_LIMITS: SignInLimits = {
  login_max_attempts: 5,
  login_window_secs: 60,
  register_max_attempts: 10,
  register_window_secs: 60,
}

export function emptyAccess(): AccessConfig {
  return { scopes: [], write_rules: [], snapshot_visibility: [], snapshot_transforms: [], rate_limits: { ...DEFAULT_LIMITS } }
}

/** The relay's checks, in plain words, with the fields each one needs. */
export const CHECKS: { type: CheckType; say: string; fields: (keyof Check)[] }[] = [
  { type: 'segment_equals_session', say: 'A part of the path is the writer', fields: ['segment'] },
  { type: 'value_field_equals_session', say: 'A field of the value is the writer', fields: ['field', 'allow_null'] },
  { type: 'state_field_equals_session', say: 'A field stored elsewhere is the writer', fields: ['lookup', 'field', 'allow_if_missing'] },
  { type: 'state_not_null', say: 'Something is set elsewhere', fields: ['lookup'] },
  { type: 'state_null', say: 'Something is not set elsewhere', fields: ['lookup'] },
  { type: 'either_state_not_null', say: 'One of two things is set', fields: ['lookup_a', 'lookup_b'] },
  { type: 'segment_not_state_field', say: 'A part of the path is not a stored field', fields: ['segment', 'lookup', 'field'] },
  { type: 'require_value_field', say: 'The value has a field', fields: ['field'] },
  { type: 'reject_unless_path_matches', say: 'Refuse paths not shaped like this', fields: ['pattern', 'message'] },
]

/** Plain names of check fields. */
export const FIELD_LABELS: Record<string, string> = {
  segment: 'Path part, such as userId',
  field: 'Field name',
  lookup: 'Address to look at, such as /chat/room/{roomId}/meta',
  lookup_a: 'First address',
  lookup_b: 'Second address',
  pattern: 'Path pattern',
  message: 'Message for the writer',
  allow_if_missing: 'Pass when nothing is stored there',
  allow_null: 'Let the writer delete (write null)',
}

let n = 0
export function newId(): string {
  n = (n + 1) % 1e6
  return `${Date.now().toString(36)}${n.toString(36)}`
}

function str(v: unknown): string | undefined {
  return typeof v === 'string' && v !== '' ? v : undefined
}

function list(v: unknown): any[] {
  return Array.isArray(v) ? v : []
}

function check(c: any): Check | null {
  if (!c || !CHECKS.some((k) => k.type === c.type)) return null
  const out: Check = { type: c.type }
  for (const k of ['lookup', 'field', 'segment', 'lookup_a', 'lookup_b', 'pattern', 'message'] as const) {
    if (str(c[k])) out[k] = c[k]
  }
  if (c.allow_if_missing === true) out.allow_if_missing = true
  if (c.allow_null === true) out.allow_null = true
  return out
}

function visible(v: unknown): Visible {
  return v === true || v === false || v === 'owner' || v === 'require_state_not_null' ? v : true
}

/** Read an app config as the relay reads it; unknown checks are dropped and counted. */
export function parseAccess(data: any): { access: AccessConfig; dropped: number } {
  let dropped = 0
  const checks = (xs: unknown) =>
    list(xs).flatMap((c) => {
      const k = check(c)
      if (!k) dropped++
      return k ? [k] : []
    })
  const limits = data?.rate_limits ?? {}
  const num = (v: unknown, d: number) => (Number.isFinite(Number(v)) && v !== null && v !== '' ? Number(v) : d)
  const access: AccessConfig = {
    scopes: list(data?.scopes).filter((s) => typeof s === 'string' && s.trim()),
    write_rules: list(data?.write_rules)
      .filter((r) => str(r?.path))
      .map((r) => ({
        id: newId(),
        path: r.path,
        mode: r.mode === 'any' ? 'any' : 'all',
        allow_null_write: r.allow_null_write === true,
        pre_checks: checks(r.pre_checks),
        checks: checks(r.checks),
      })),
    snapshot_visibility: list(data?.snapshot_visibility).map((v) => {
      const out: VisibilityRule = { id: newId(), visible: visible(v?.visible) }
      for (const k of ['path', 'path_contains', 'owner_segment', 'lookup', 'public_sub', 'unless_set'] as const) {
        if (str(v?.[k])) out[k] = v[k]
      }
      return out
    }),
    snapshot_transforms: list(data?.snapshot_transforms)
      .filter((t) => str(t?.path))
      .map((t) => ({ id: newId(), path: t.path, redact_fields: list(t.redact_fields).filter((f) => typeof f === 'string') })),
    rate_limits: {
      login_max_attempts: num(limits.login_max_attempts, DEFAULT_LIMITS.login_max_attempts),
      login_window_secs: num(limits.login_window_secs, DEFAULT_LIMITS.login_window_secs),
      register_max_attempts: num(limits.register_max_attempts, DEFAULT_LIMITS.register_max_attempts),
      register_window_secs: num(limits.register_window_secs, DEFAULT_LIMITS.register_window_secs),
    },
  }
  return { access, dropped }
}

/**
 * Settings saved by Bridges before 5.1, in a shape the relay never read:
 * scopes as {action, pattern}, camelCase lists, a `snapshot` group and
 * check types the relay does not have (those are dropped and counted).
 */
export function migrateAccess(old: any): { access: AccessConfig; dropped: number } {
  if (!old || typeof old !== 'object') return { access: emptyAccess(), dropped: 0 }
  if (Array.isArray(old.write_rules) || Array.isArray(old.snapshot_visibility) || old.scopes?.every?.((s: unknown) => typeof s === 'string')) {
    return parseAccess(old)
  }
  const OLD_CHECKS: Record<string, CheckType> = { require_state_not_null: 'state_not_null' }
  const relayCheck = (c: any) => (OLD_CHECKS[c?.type] ? { type: OLD_CHECKS[c.type], lookup: c.scope ?? c.lookup } : c)
  const rl = old.rateLimits ?? {}
  return parseAccess({
    scopes: list(old.scopes).map((s) => (s?.action && s?.pattern ? `${s.action}:${s.pattern}` : s)),
    write_rules: list(old.writeRules).map((r) => ({
      path: r?.path,
      pre_checks: list(r?.preChecks).map(relayCheck),
      checks: list(r?.checks).map(relayCheck),
    })),
    snapshot_visibility: list(old.visibility).map((v) => ({
      [v?.type === 'contains' ? 'path_contains' : 'path']: v?.type === 'catchall' ? undefined : v?.pattern,
      visible: v?.visible,
    })),
    snapshot_transforms: list(old.snapshotTransforms).map((t) => ({ path: t?.path, redact_fields: t?.redactFields })),
    rate_limits: {
      login_max_attempts: rl.loginMaxAttempts,
      login_window_secs: rl.loginWindow,
      register_max_attempts: rl.registerMaxAttempts,
      register_window_secs: rl.registerWindow,
    },
  })
}

/** The app config file the relay reads: no editor ids, empty parts left out. */
export function toAppConfigFile(a: AccessConfig): Record<string, unknown> {
  const out: Record<string, unknown> = {}
  const scopes = a.scopes.map((s) => s.trim()).filter(Boolean)
  if (scopes.length) out.scopes = scopes
  if (a.write_rules.length) {
    out.write_rules = a.write_rules.map(({ id: _id, mode, allow_null_write, pre_checks, ...r }) => ({
      ...r,
      ...(mode === 'any' ? { mode } : {}),
      ...(allow_null_write ? { allow_null_write } : {}),
      ...(pre_checks.length ? { pre_checks } : {}),
    }))
  }
  if (a.snapshot_transforms.length) out.snapshot_transforms = a.snapshot_transforms.map(({ id: _id, ...t }) => t)
  if (a.snapshot_visibility.length) out.snapshot_visibility = a.snapshot_visibility.map(({ id: _id, ...v }) => v)
  out.rate_limits = { ...a.rate_limits }
  return out
}

/** Whether there is anything for the Studio to enforce. */
export function hasAccessRules(a: AccessConfig): boolean {
  return a.scopes.length + a.write_rules.length + a.snapshot_visibility.length + a.snapshot_transforms.length > 0
}
