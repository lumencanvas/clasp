// Turns the configurator's rule cards into a rules file in the format
// `clasp-relay --rules` reads (docs/reference/rules-schema.md).

export const TRANSFORM_TYPES = ['identity', 'scale', 'clamp', 'threshold', 'invert']

// Fields each transform type takes, with their defaults.
export const TRANSFORM_FIELDS = {
  identity: {},
  scale: { factor: 1, offset: 0 },
  clamp: { min: 0, max: 1 },
  threshold: { value: 0.5 },
  invert: { min: 0, max: 1 }
}

// A value typed into a text field: JSON when it parses (numbers, true,
// false, null, arrays, objects, quoted strings), the text itself otherwise.
export function parseValue(text) {
  if (typeof text !== 'string') return text
  const trimmed = text.trim()
  if (trimmed === '') return ''
  try {
    return JSON.parse(trimmed)
  } catch {
    return text
  }
}

function toTrigger(t) {
  switch (t.type) {
    case 'on_change':
    case 'on_event':
      return t.address ? { type: t.type, pattern: t.address } : null
    case 'on_threshold':
      if (!t.address || typeof t.threshold !== 'number' || Number.isNaN(t.threshold)) return null
      return { type: t.type, address: t.address, [t.direction === 'below' ? 'below' : 'above']: t.threshold }
    case 'on_interval':
      return t.seconds > 0 ? { type: t.type, seconds: Math.round(t.seconds) } : null
    default:
      return null
  }
}

function toTransform(t) {
  if (!t || typeof t !== 'object' || !TRANSFORM_FIELDS[t.type]) return null
  const out = { type: t.type }
  for (const [field, fallback] of Object.entries(TRANSFORM_FIELDS[t.type])) {
    const v = Number(t[field])
    out[field] = Number.isFinite(v) ? v : fallback
  }
  return out
}

function toAction(a) {
  if (a.type === 'delay') {
    const ms = Number(a.delayMs)
    return ms > 0 ? { type: 'delay', milliseconds: Math.round(ms) } : null
  }
  if (!a.address) return null
  if (a.type === 'set') return { type: 'set', address: a.address, value: parseValue(a.value ?? '') }
  if (a.type === 'publish') {
    const out = { type: 'publish', address: a.address }
    if (a.value !== undefined && a.value !== '') out.value = parseValue(a.value)
    return out
  }
  if (a.type === 'set_from_trigger') {
    const out = { type: 'set_from_trigger', address: a.address }
    const transform = toTransform(a.transform)
    if (transform && transform.type !== 'identity') out.transform = transform
    return out
  }
  return null
}

// Rules missing a trigger or every action are left out: the relay refuses
// a file with such a rule. So does a repeated id, which links saved by
// earlier versions of this page can hold; a repeat gets a suffix.
export function rulesFile(rules) {
  const out = []
  const ids = new Set()
  for (const r of rules || []) {
    const trigger = toTrigger(r.trigger || {})
    const actions = (r.actions || []).map(toAction).filter(Boolean)
    if (!trigger || !actions.length) continue
    const base = r.id || 'rule'
    let id = base
    for (let n = 2; ids.has(id); n++) id = `${base}_${n}`
    ids.add(id)
    const rule = { id }
    if (r.name) rule.name = r.name
    rule.trigger = trigger
    const conditions = (r.conditions || [])
      .filter(c => c.address)
      .map(c => ({ address: c.address, op: c.operator || 'eq', value: parseValue(c.value ?? '') }))
    if (conditions.length) rule.conditions = conditions
    rule.actions = actions
    // The card takes milliseconds; the file takes seconds.
    if (r.cooldown > 0) rule.cooldown = r.cooldown / 1000
    out.push(rule)
  }
  return { rules: out }
}
