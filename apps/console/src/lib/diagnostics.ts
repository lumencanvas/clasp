// The Diagnostics API's answers (crates/clasp-console/src/http/diagnostics_api.rs).

export type CheckState = 'ok' | 'warn' | 'bad' | 'off'

export interface Check {
  id: string
  group: string
  title: string
  state: CheckState
  detail: string
  fix?: string
  flag?: string
}

export interface ChecksBody { ran_at: number; checks: Check[] }

export interface Drops { param: number; event: number; stream: number; gesture: number; timeline: number }

export interface Behind {
  id: string
  name: string
  transport: string | null
  address: string | null
  queued: number
  queued_bytes: number
  dropped: number
  drops: Drops
  frames_out: number
  connected_s: number
}

export interface Told { code: number; message: string; address: string | null; ago_ms: number }

export interface Offender { id: string; name: string; subject: string | null; refused: number; last: Told | null }

/** `from` is where it connected from; `address` is what the refusal was about. */
export interface RefusedHello extends Told { name: string; transport: string | null; from: string | null }

export interface CodeCount { code: number; count: number; total: number; last_message: string }

export interface Refused { codes: CodeCount[]; clients: Offender[]; hellos: RefusedHello[] }

export interface LogLevel { current: string; started: string }

export interface LogLine { at: number; level: string; target: string; message: string }

export interface DiagnosticsBody {
  since: number
  behind: Behind[]
  refused: Refused
  log: LogLevel | null
  warnings: LogLine[] | null
}

/** A check's state as the page says it. */
export const STATE_WORDS: Record<CheckState, string> = { ok: 'OK', warn: 'Look', bad: 'Broken', off: 'Off' }
export const STATE_PILL: Record<CheckState, string> = { ok: 'ok', warn: 'warn', bad: 'bad', off: '' }

/** What a client lost, by signal type, as words: "12 events, 340 streams". */
export function lost(d: Drops): string {
  const parts: string[] = []
  const add = (n: number, one: string, many: string) => {
    if (n > 0) parts.push(`${n.toLocaleString('en-US')} ${n === 1 ? one : many}`)
  }
  add(d.param, 'value', 'values')
  add(d.event, 'event', 'events')
  add(d.stream, 'stream frame', 'stream frames')
  add(d.gesture, 'gesture frame', 'gesture frames')
  add(d.timeline, 'timeline frame', 'timeline frames')
  return parts.join(', ')
}
