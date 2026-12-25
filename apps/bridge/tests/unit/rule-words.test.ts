import { describe, expect, it } from 'vitest'
import { ruleWords } from '../../src/lib/rule-words'

describe('ruleWords', () => {
  it('says a rule in one sentence', () => {
    expect(ruleWords({
      id: 'r', name: '', enabled: true,
      trigger: { type: 'on_threshold', address: '/temp', above: 30 },
      conditions: [{ address: '/mode', operator: 'eq', value: 'auto' }],
      actions: [{ type: 'set', address: '/fan', value: 1 }, { type: 'delay', address: '', delayMs: 250 }],
    })).toBe('When /temp goes over 30, if /mode is auto: set /fan to 1, then wait 250 ms.')
  })

  it('reads older threshold rules', () => {
    expect(ruleWords({
      id: 'r', name: '', enabled: true,
      trigger: { type: 'on_threshold', address: '/t', threshold: 5, direction: 'both' },
      conditions: [], actions: [{ type: 'publish', address: '/alarm' }],
    })).toBe('When /t goes over 5 or under 5: send /alarm.')
  })
})
