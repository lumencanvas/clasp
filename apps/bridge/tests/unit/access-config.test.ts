import { readFileSync } from 'node:fs'
import { describe, expect, it } from 'vitest'
import { accessProblems, emptyAccess, hasAccessRules, migrateAccess, parseAccess, toAppConfigFile } from '../../src/lib/access-config'

const strip = (x: any): any => JSON.parse(JSON.stringify(x, (k, v) => (k === 'id' ? undefined : v)))

describe('access config', () => {
  it('opens the chat app config and writes back what the relay reads', () => {
    const json = JSON.parse(readFileSync(new URL('../../../../deploy/relay/config/chat.json', import.meta.url), 'utf8'))
    const { access, dropped } = parseAccess(json)
    expect(dropped).toBe(0)
    expect(access.write_rules.length).toBe(json.write_rules.length)
    const file = toAppConfigFile(access)
    // Every rule, check and visibility rule survives the round trip.
    expect(strip(file.write_rules)).toEqual(strip(json.write_rules).map((r: any) => {
      const { mode, allow_null_write, pre_checks, ...rest } = r
      return { ...rest, ...(mode === 'any' ? { mode } : {}), ...(allow_null_write ? { allow_null_write } : {}), ...(pre_checks?.length ? { pre_checks } : {}) }
    }))
    expect(strip(file.snapshot_visibility)).toEqual(json.snapshot_visibility)
    expect(file.scopes).toEqual(json.scopes)
  })

  it('moves settings saved by older Bridges into the relay shape', () => {
    const { access, dropped } = migrateAccess({
      scopes: [{ id: '1', name: 'Own', action: 'write', pattern: '/users/{user_id}/**' }],
      writeRules: [{ id: '2', path: '/rooms/{room}', preChecks: [{ type: 'require_auth' }], checks: [{ type: 'require_state_not_null', scope: '/rooms/{room}/meta' }] }],
      visibility: [{ id: '3', type: 'contains', pattern: '/private', visible: false }],
      snapshotTransforms: [{ id: '4', path: '/users/**', redactFields: ['email'] }],
      rateLimits: { loginMaxAttempts: 3, loginWindow: 120, registerMaxAttempts: 2, registerWindow: 600 },
    })
    expect(dropped).toBe(1)
    expect(toAppConfigFile(access)).toEqual({
      scopes: ['write:/users/{userId}/**'],
      write_rules: [{ path: '/rooms/{room}', checks: [{ type: 'state_not_null', lookup: '/rooms/{room}/meta' }] }],
      snapshot_transforms: [{ path: '/users/**', redact_fields: ['email'] }],
      snapshot_visibility: [{ path_contains: '/private', visible: false }],
      rate_limits: { login_max_attempts: 3, login_window_secs: 120, register_max_attempts: 2, register_window_secs: 600 },
    })
  })

  it('names what the relay would refuse', () => {
    const a = emptyAccess()
    expect(accessProblems(a)).toEqual([])
    a.write_rules.push({ id: 'w', path: '/room/{id}', mode: 'all', allow_null_write: false, pre_checks: [], checks: [{ type: 'state_field_equals_session', field: 'owner' }] })
    a.snapshot_visibility.push({ id: 'v', path: '', visible: true }, { id: 'o', path_contains: '/x', visible: 'owner', owner_segment: 'userId' })
    a.rate_limits.login_max_attempts = 2.5
    ;(a.rate_limits as any).login_window_secs = ''
    const problems = accessProblems(a)
    expect(problems).toHaveLength(5)
    expect(problems[0]).toContain('address to look at')
    expect(problems[1]).toContain('Visibility rule 1')
    expect(problems[2]).toContain('owner')
    expect(problems[3]).toContain('Sign-in tries')
    expect(problems[4]).toContain('Sign-in seconds')
  })

  it('knows when there is nothing to enforce', () => {
    expect(hasAccessRules(emptyAccess())).toBe(false)
    expect(hasAccessRules({ ...emptyAccess(), scopes: ['read:/**'] })).toBe(true)
  })
})
