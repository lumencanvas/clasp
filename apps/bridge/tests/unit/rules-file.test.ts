import { describe, expect, it } from 'vitest'
import { fromRulesFile, toRulesFile, typedValue } from '../../src/lib/rules-file'

const base = { name: '', enabled: true, conditions: [], cooldown: 0 }

describe('toRulesFile', () => {
  it('keeps ids, renames fields the relay way and skips disabled rules', () => {
    const file = toRulesFile([
      {
        ...base, id: 'fan', name: 'Fan on', cooldown: 1500,
        trigger: { type: 'on_threshold', address: '/temp', threshold: 30, direction: 'rising' },
        conditions: [{ address: '/mode', operator: 'eq', value: 'auto' }],
        actions: [{ type: 'set', address: '/fan', value: '1' }, { type: 'delay', address: '', delayMs: 250 }],
      },
      { ...base, id: 'off', enabled: false, trigger: { type: 'on_change', address: '/x' }, actions: [{ type: 'set', address: '/y', value: '0' }] },
    ] as any)
    expect(file).toEqual({
      rules: [{
        id: 'fan', name: 'Fan on', cooldown: 1.5,
        trigger: { type: 'on_threshold', address: '/temp', above: 30 },
        conditions: [{ address: '/mode', op: 'eq', value: 'auto' }],
        actions: [{ type: 'set', address: '/fan', value: 1 }, { type: 'delay', milliseconds: 250 }],
      }],
    })
  })

  it('maps each trigger', () => {
    const t = (trigger: any) => toRulesFile([{ ...base, id: 'r', trigger, actions: [{ type: 'publish', address: '/a' }] }] as any).rules[0].trigger
    expect(t({ type: 'on_change', address: '/a/**' })).toEqual({ type: 'on_change', pattern: '/a/**' })
    expect(t({ type: 'on_event', event: '/go' })).toEqual({ type: 'on_event', pattern: '/go' })
    expect(t({ type: 'on_interval', seconds: 0.4 })).toEqual({ type: 'on_interval', seconds: 1 })
    expect(t({ type: 'on_threshold', address: '/t', threshold: 5, direction: 'both' })).toEqual({ type: 'on_threshold', address: '/t', above: 5, below: 5 })
    expect(t({ type: 'on_threshold', address: '/t', below: 2 })).toEqual({ type: 'on_threshold', address: '/t', below: 2 })
  })

  it('reads typed-in values as JSON where they are', () => {
    expect([typedValue('0.5'), typedValue('true'), typedValue('hi'), typedValue('-3e2'), typedValue(4)]).toEqual([0.5, true, 'hi', -300, 4])
  })
})

describe('fromRulesFile', () => {
  const file = {
    rules: [
      {
        id: 'alert', name: 'High temperature', cooldown: 60,
        trigger: { type: 'on_threshold', address: '/sensors/temp', above: 30 },
        conditions: [{ address: '/system/alerts-enabled', op: 'eq', value: true }],
        actions: [{ type: 'publish', address: '/alerts/temp', value: 'hot' }, { type: 'delay', milliseconds: 500 }],
      },
      { id: 'mirror', trigger: { type: 'on_change', pattern: '/in/*' }, actions: [{ type: 'set_from_trigger', address: '/out', transform: { type: 'scale', factor: 2, offset: 1 } }] },
      { id: 'odd', trigger: { type: 'on_change', pattern: '/a' }, actions: [{ type: 'teleport' }] },
    ],
  }

  it('reads what the relay reads, and writes it back the same', () => {
    const { rules, dropped } = fromRulesFile(file)
    expect(dropped).toBe(1)
    expect(rules.map((r) => r.name)).toEqual(['High temperature', 'mirror'])
    expect(rules[0].cooldown).toBe(60000)
    expect(toRulesFile(rules).rules).toEqual([
      { ...file.rules[0] },
      { ...file.rules[1], name: 'mirror', conditions: [] },
    ])
  })

  it('shapes set-from-trigger values with each relay transform', () => {
    const t = (shape: any) => (toRulesFile([{ ...base, id: 'r', trigger: { type: 'on_change', address: '/a' }, actions: [{ type: 'set_from_trigger', address: '/b', shape }] }] as any).rules[0].actions as any)[0].transform
    expect(t({ type: 'clamp', min: 0.1, max: 0.9 })).toEqual({ type: 'clamp', min: 0.1, max: 0.9 })
    expect(t({ type: 'invert' })).toEqual({ type: 'invert' })
    // The relay gives true over and false under, and refuses other outputs.
    expect(t({ type: 'threshold', value: 0.5, above: 'on', below: '0' })).toEqual({ type: 'threshold', value: 0.5 })
  })
})
