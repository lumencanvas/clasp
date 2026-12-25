// Rules written on the Rules page, as the relay's rules file reads them
// (crates/clasp-rules/src/file.rs). The relay refuses unknown fields and
// rules without an id, so every field is mapped by name, not copied.

import type { Rule, RuleAction, RuleCondition, RuleShape, RuleTrigger } from './types'

/** A typed-in value as JSON: numbers and true/false as such, else text. */
export function typedValue(v: unknown): unknown {
  if (typeof v !== 'string') return v ?? null
  const t = v.trim()
  if (t === '') return ''
  if (t === 'true') return true
  if (t === 'false') return false
  if (t === 'null') return null
  if (/^-?(\d+\.?\d*|\.\d+)([eE][-+]?\d+)?$/.test(t)) return Number(t)
  return v
}

function trigger(t: RuleTrigger): Record<string, unknown> {
  switch (t.type) {
    case 'on_change':
      return { type: 'on_change', pattern: t.address ?? '' }
    case 'on_event':
      return { type: 'on_event', pattern: t.event || t.address || '' }
    case 'on_interval':
      return { type: 'on_interval', seconds: Math.max(1, Math.round(Number(t.seconds) || 1)) }
    case 'on_threshold': {
      const out: Record<string, unknown> = { type: 'on_threshold', address: t.address ?? '' }
      if (t.above !== undefined || t.below !== undefined) {
        if (t.above !== undefined) out.above = Number(t.above)
        if (t.below !== undefined) out.below = Number(t.below)
        return out
      }
      // Older rules: one threshold and a direction. The relay compares
      // levels, so rising means above it and falling below it.
      const at = Number(t.threshold ?? 0)
      if (t.direction !== 'falling') out.above = at
      if (t.direction === 'falling' || t.direction === 'both') out.below = at
      return out
    }
  }
}

function num(v: unknown, d = 0): number {
  const n = Number(v)
  return Number.isFinite(n) ? n : d
}

function shape(t: RuleShape): Record<string, unknown> {
  switch (t.type) {
    case 'scale':
      return { type: 'scale', factor: num(t.factor, 1), offset: num(t.offset) }
    case 'clamp':
      return { type: 'clamp', min: num(t.min), max: num(t.max, 1) }
    case 'invert': {
      const out: Record<string, unknown> = { type: 'invert' }
      if (t.min !== undefined) out.min = num(t.min)
      if (t.max !== undefined) out.max = num(t.max, 1)
      return out
    }
    // The relay's threshold gives true over the value and false under it,
    // and refuses a file that asks for anything else; older rules that
    // chose their own outputs are written with these.
    case 'threshold':
      return { type: 'threshold', value: num(t.value) }
  }
}

function action(a: RuleAction): Record<string, unknown> {
  switch (a.type) {
    case 'set':
      return { type: 'set', address: a.address, value: typedValue(a.value) }
    case 'publish':
      return a.value === undefined || a.value === ''
        ? { type: 'publish', address: a.address }
        : { type: 'publish', address: a.address, value: typedValue(a.value) }
    case 'set_from_trigger':
      return a.shape ? { type: 'set_from_trigger', address: a.address, transform: shape(a.shape) } : { type: 'set_from_trigger', address: a.address }
    case 'delay':
      return { type: 'delay', milliseconds: Math.max(0, Math.round(Number(a.delayMs) || 0)) }
  }
}

/** The enabled rules as a relay rules file. */
export function toRulesFile(rules: Rule[]): { rules: Record<string, unknown>[] } {
  return {
    rules: rules
      .filter((r) => r.enabled)
      .map((r) => {
        const out: Record<string, unknown> = {
          id: r.id,
          name: r.name || r.id,
          trigger: trigger(r.trigger),
          conditions: (r.conditions ?? []).map((c) => ({ address: c.address, op: c.operator, value: typedValue(c.value) })),
          actions: r.actions.map(action),
        }
        // The Rules page counts cooldown in milliseconds; the file in seconds.
        if (r.cooldown) out.cooldown = r.cooldown / 1000
        return out
      }),
  }
}

const OPS = ['eq', 'ne', 'gt', 'gte', 'lt', 'lte']

function shown(v: unknown): number | string {
  return typeof v === 'number' || typeof v === 'string' ? v : JSON.stringify(v ?? null)
}

/**
 * A relay rules file as rules for the Rules page; a rule the page cannot
 * show is left out and counted.
 */
export function fromRulesFile(data: any): { rules: Rule[]; dropped: number } {
  const list: any[] = Array.isArray(data) ? data : Array.isArray(data?.rules) ? data.rules : []
  let dropped = 0
  const rules: Rule[] = []
  for (const r of list) {
    const t = r?.trigger
    let trig: RuleTrigger | null = null
    if (t?.type === 'on_change') trig = { type: 'on_change', address: String(t.pattern ?? '') }
    else if (t?.type === 'on_event') trig = { type: 'on_event', event: String(t.pattern ?? '') }
    else if (t?.type === 'on_interval') trig = { type: 'on_interval', seconds: num(t.seconds, 1) }
    else if (t?.type === 'on_threshold') {
      trig = { type: 'on_threshold', address: String(t.address ?? '') }
      if (t.above !== undefined) trig.above = num(t.above)
      if (t.below !== undefined) trig.below = num(t.below)
    }
    const actions: RuleAction[] = []
    let ok = !!trig && typeof r?.id === 'string' && r.id !== ''
    for (const a of Array.isArray(r?.actions) ? r.actions : []) {
      if (a?.type === 'set') actions.push({ type: 'set', address: a.address, value: shown(a.value) })
      else if (a?.type === 'publish') actions.push({ type: 'publish', address: a.address, ...(a.value !== undefined ? { value: shown(a.value) } : {}) })
      else if (a?.type === 'delay') actions.push({ type: 'delay', address: '', delayMs: num(a.milliseconds) })
      else if (a?.type === 'set_from_trigger') {
        const tf = a.transform
        if (!tf || tf.type === 'identity') actions.push({ type: 'set_from_trigger', address: a.address })
        else if (['scale', 'clamp', 'invert', 'threshold'].includes(tf.type)) {
          const { type, ...rest } = tf
          actions.push({ type: 'set_from_trigger', address: a.address, shape: { type, ...rest } })
        } else ok = false
      } else ok = false
    }
    const conditions: RuleCondition[] = []
    for (const c of Array.isArray(r?.conditions) ? r.conditions : []) {
      if (!OPS.includes(c?.op)) ok = false
      else conditions.push({ address: c.address, operator: c.op, value: shown(c.value) })
    }
    if (!ok || !actions.length) {
      dropped++
      continue
    }
    rules.push({
      id: r.id,
      name: typeof r.name === 'string' && r.name ? r.name : r.id,
      enabled: r.enabled !== false,
      trigger: trig!,
      conditions,
      actions,
      ...(r.cooldown ? { cooldown: num(r.cooldown) * 1000 } : {}),
    })
  }
  return { rules, dropped }
}

/**
 * Rules as a snapshot keeps them (the Rules page's own form), each read
 * through the relay's file form so only rules the relay will run are kept.
 */
export function readRules(data: unknown): { rules: Rule[]; dropped: number } {
  const list: any[] = Array.isArray(data) ? data : []
  const rules: Rule[] = []
  for (const r of list) {
    try {
      const [read] = fromRulesFile(toRulesFile([{ ...r, enabled: true }])).rules
      if (read) rules.push({ ...read, enabled: r.enabled !== false })
    } catch {
      // Not a rule this page can read; counted below.
    }
  }
  return { rules, dropped: list.length - rules.length }
}
