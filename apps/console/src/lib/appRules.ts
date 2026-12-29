// The app config in words: write rules, their checks, and what clients see.
// Field names follow docs/server/app-config.md.

export interface Check {
  type: string
  lookup?: string
  lookup_a?: string
  lookup_b?: string
  field?: string
  segment?: string
  pattern?: string
  message?: string
  allow_if_missing?: boolean
  allow_null?: boolean
}

export interface WriteRule {
  path: string
  allow_null_write: boolean
  mode: 'all' | 'any'
  pre_checks: Check[]
  checks: Check[]
}

export interface Transform { path: string; redact_fields: string[] }

export interface Visibility {
  path?: string | null
  path_contains?: string | null
  visible: boolean | string
  owner_segment?: string | null
  lookup?: string | null
  public_sub?: string | null
  unless_set?: string | null
}

export interface RateLimits {
  login_max_attempts: number
  login_window_secs: number
  register_max_attempts: number
  register_window_secs: number
}

export interface AppConfig {
  scopes: string[]
  write_rules: WriteRule[]
  snapshot_transforms: Transform[]
  snapshot_visibility: Visibility[]
  rate_limits: RateLimits | null
}

export interface AppBody {
  available: boolean
  file: string | null
  in_force: AppConfig | null
  file_changed: boolean
  file_problem: string | null
  warnings: string[]
}

export interface Verdict { passed: boolean; detail: string | null }

export interface Tried {
  rule: number | null
  captures: Record<string, string>
  pre_checks: Verdict[]
  checks: Verdict[]
  skipped: string | null
  passed: boolean
  told: string | null
  scopes: string[] | null
  scope: string | null
}

/** A state address a check reads. */
const at = (lookup?: string) => (lookup === '{address}' ? 'this address' : lookup ?? '?')

/** What a check asks, in words. `{session}` is the writer's user id. */
export function checkWords(c: Check): string {
  switch (c.type) {
    case 'state_field_equals_session':
      return `the ${c.field} of the value at ${at(c.lookup)} is the writer${c.allow_if_missing ? ', or nothing is there yet' : ''}`
    case 'state_not_null':
      return `a value is set at ${at(c.lookup)}`
    case 'state_null':
      return `nothing is set at ${at(c.lookup)}`
    case 'value_field_equals_session':
      return `the written value's ${c.field} is the writer${c.allow_null ? ', or the value is null' : ''}`
    case 'segment_equals_session':
      return `{${c.segment}} in the address is the writer`
    case 'segment_not_state_field':
      return `{${c.segment}} in the address is not the ${c.field} of the value at ${at(c.lookup)}`
    case 'either_state_not_null':
      return `a value is set at ${at(c.lookup_a)} or at ${at(c.lookup_b)}`
    case 'require_value_field':
      return `the written value has a ${c.field}`
    case 'reject_unless_path_matches':
      return `the address matches ${c.pattern}, else the writer is told "${c.message}"`
    default:
      return c.type
  }
}

/** Which addresses a visibility rule covers. */
export function visibilityWhere(v: Visibility): string {
  if (v.path && v.path_contains) return `${v.path}, containing "${v.path_contains}"`
  if (v.path) return v.path
  if (v.path_contains) return `addresses containing "${v.path_contains}"`
  return 'every address'
}

/** Who sees what a visibility rule covers. */
export function visibilityWords(v: Visibility): string {
  let words: string
  if (v.visible === true) words = 'everyone sees it'
  else if (v.visible === false) words = 'no client sees it'
  else if (v.visible === 'owner') words = `only the user named by {${v.owner_segment}} sees it${v.public_sub ? `, except under ${v.public_sub}, which everyone sees` : ''}`
  else if (v.visible === 'require_state_not_null') words = `a client sees it only while a value is set at ${v.lookup}`
  else words = String(v.visible)
  if (v.unless_set) words += `; hidden from a client while a value is set at ${v.unless_set}`
  return words
}

/** A scope template, with the user's id in it. */
export const expand = (template: string, user: string) => template.split('{userId}').join(user || '{userId}')
