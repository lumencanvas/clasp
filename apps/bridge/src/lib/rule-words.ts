// A rule in one plain sentence, for the list on the Rules page.
import type { Rule, RuleAction, RuleCondition, RuleShape, RuleTrigger } from './types'

const OPS: Record<string, string> = { eq: 'is', ne: 'is not', gt: 'is over', gte: 'is at least', lt: 'is under', lte: 'is at most' }

export function triggerWords(t: RuleTrigger): string {
  switch (t.type) {
    case 'on_change':
      return `When ${t.address || 'an address'} changes`
    case 'on_event':
      return `When ${t.event || t.address || 'an event'} fires`
    case 'on_interval':
      return `Every ${t.seconds ?? 1} s`
    case 'on_threshold': {
      const a = t.address || 'a value'
      let above = t.above
      let below = t.below
      if (above === undefined && below === undefined && t.threshold !== undefined) {
        if (t.direction !== 'falling') above = t.threshold
        if (t.direction === 'falling' || t.direction === 'both') below = t.threshold
      }
      if (above !== undefined && below !== undefined) return `When ${a} goes over ${above} or under ${below}`
      if (below !== undefined) return `When ${a} goes under ${below}`
      return `When ${a} goes over ${above ?? 0}`
    }
  }
}

function conditionWords(c: RuleCondition): string {
  return `${c.address} ${OPS[c.operator] ?? c.operator} ${c.value}`
}

function shapeWords(t: RuleShape): string {
  switch (t.type) {
    case 'scale':
      return `times ${t.factor ?? 1} plus ${t.offset ?? 0}`
    case 'clamp':
      return `kept from ${t.min ?? 0} to ${t.max ?? 1}`
    case 'invert':
      return `flipped in ${t.min ?? 0} to ${t.max ?? 1}`
    case 'threshold':
      return `${t.above ?? 1} over ${t.value ?? 0}, else ${t.below ?? 0}`
  }
}

export function actionWords(a: RuleAction): string {
  switch (a.type) {
    case 'set':
      return `set ${a.address} to ${a.value ?? ''}`
    case 'publish':
      return a.value === undefined || a.value === '' ? `send ${a.address}` : `send ${a.address} with ${a.value}`
    case 'set_from_trigger':
      return `set ${a.address} from it${a.shape ? `, ${shapeWords(a.shape)}` : ''}`
    case 'delay':
      return `wait ${a.delayMs ?? 0} ms`
  }
}

export function ruleWords(r: Rule): string {
  const when = triggerWords(r.trigger)
  const iff = r.conditions.length ? `, if ${r.conditions.map(conditionWords).join(' and ')}` : ''
  return `${when}${iff}: ${r.actions.map(actionWords).join(', then ')}.`
}
