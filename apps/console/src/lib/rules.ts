// Rules as the rules file spells them (docs/reference/rules-schema.md), and
// a sentence for each, so a list of rules reads as what they do.
// Values are any JSON; typed loosely, as Vue cannot unwrap a recursive type
// in a ref.
type Value = unknown

export type Trigger =
  | { type: 'on_change'; pattern: string }
  | { type: 'on_event'; pattern: string }
  | { type: 'on_threshold'; address: string; above?: number; below?: number }
  | { type: 'on_interval'; seconds: number }

export type Op = 'eq' | 'ne' | 'gt' | 'gte' | 'lt' | 'lte'
export interface Condition { address: string; op: Op; value: Value }

export type Transform =
  | { type: 'identity' }
  | { type: 'scale'; factor: number; offset: number }
  | { type: 'clamp'; min: number; max: number }
  | { type: 'threshold'; value: number }
  | { type: 'invert'; min: number; max: number }

export type RuleAction =
  | { type: 'set'; address: string; value: Value }
  | { type: 'publish'; address: string; value?: Value; signal?: string }
  | { type: 'set_from_trigger'; address: string; transform?: Transform }
  | { type: 'delay'; milliseconds: number }

export interface Rule {
  id: string
  name?: string
  enabled?: boolean
  trigger: Trigger
  conditions?: Condition[]
  actions: RuleAction[]
  cooldown?: number
}

export interface RuleRow { id: string; rule: Rule; notes: string[] }

const ops: Record<Op, string> = { eq: 'is', ne: 'is not', gt: 'is over', gte: 'is at least', lt: 'is under', lte: 'is at most' }
const show = (v: unknown) => JSON.stringify(v)

export function when(t: Trigger): string {
  switch (t.type) {
    case 'on_change': return `When a value at ${t.pattern} changes`
    case 'on_event': return `When an event at ${t.pattern} is published`
    case 'on_interval': return `Every ${t.seconds} second${t.seconds === 1 ? '' : 's'}`
    case 'on_threshold': {
      const parts = [t.above !== undefined ? `goes over ${t.above}` : '', t.below !== undefined ? `goes under ${t.below}` : ''].filter(Boolean)
      return `When ${t.address} ${parts.join(' or ')}`
    }
  }
}

export function shape(t?: Transform): string {
  if (!t || t.type === 'identity') return 'as it is'
  switch (t.type) {
    case 'scale': return t.offset ? `times ${t.factor}, plus ${t.offset}` : `times ${t.factor}`
    case 'clamp': return `kept between ${t.min} and ${t.max}`
    case 'threshold': return `as true when over ${t.value}`
    case 'invert': return `turned upside down between ${t.min} and ${t.max}`
  }
}

export function does(a: RuleAction): string {
  switch (a.type) {
    case 'set': return `set ${a.address} to ${show(a.value)}`
    case 'publish': return `publish ${a.signal && a.signal !== 'event' ? `a ${a.signal}` : 'an event'} at ${a.address}${a.value !== undefined ? ` with ${show(a.value)}` : ''}`
    case 'set_from_trigger': return `set ${a.address} to the value ${shape(a.transform)}`
    case 'delay': return `wait ${a.milliseconds} ms`
  }
}

/** The whole rule in one sentence. */
export function sentence(r: Rule): string {
  const conditions = (r.conditions ?? []).map((c) => `${c.address} ${ops[c.op]} ${show(c.value)}`)
  const head = when(r.trigger) + (conditions.length ? `, and ${conditions.join(' and ')}` : '')
  const tail = r.actions.map(does).join(', then ')
  const cool = r.cooldown ? ` At most once every ${r.cooldown} s.` : ''
  return `${head}: ${tail}.${cool}`
}

export function blank(): Rule {
  return { id: '', trigger: { type: 'on_change', pattern: '/' }, actions: [{ type: 'set', address: '/', value: 1 }] }
}

export const opNames = ops
