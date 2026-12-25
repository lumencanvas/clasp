import { createRequire } from 'node:module'
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { afterEach, describe, expect, it } from 'vitest'

const require = createRequire(import.meta.url)
const { createLeftovers, isStudio } = require('../../electron/ipc/leftovers.js')

const RELAY = '/Applications/CLASP Bridge.app/Contents/Resources/bin/clasp-relay'

let dir = ''
afterEach(() => { if (dir) rmSync(dir, { recursive: true, force: true }) })

describe('createLeftovers', () => {
  it('stops only the Studios still running that program, once', () => {
    dir = mkdtempSync(join(tmpdir(), 'leftovers-'))
    const killed: number[] = []
    const earlier = createLeftovers(dir, { self: 9, check: () => true, alive: () => true, kill: () => {} })
    earlier.remember(111, RELAY)
    earlier.remember(222, RELAY)
    earlier.remember(333, RELAY)
    earlier.forget(333)
    // The Bridge that started them (9) is gone; 222 is now another program.
    const l = createLeftovers(dir, {
      self: 10,
      alive: () => false,
      check: (pid: number, exe: string) => pid !== 222 && exe === RELAY,
      kill: (pid: number) => killed.push(pid),
    })
    expect(l.stop()).toEqual([111])
    expect(killed).toEqual([111])
    expect(l.stop()).toEqual([])
  })

  it('leaves the Studio of a Bridge still running', () => {
    dir = mkdtempSync(join(tmpdir(), 'leftovers-'))
    createLeftovers(dir, { self: 9 }).remember(111, RELAY)
    const killed: number[] = []
    const l = createLeftovers(dir, { self: 10, alive: (pid: number) => pid === 9, check: () => true, kill: (pid: number) => killed.push(pid) })
    expect(l.stop()).toEqual([])
    expect(killed).toEqual([])
    // Still recorded, for when that Bridge is gone.
    const later = createLeftovers(dir, { self: 11, alive: () => false, check: () => true, kill: (pid: number) => killed.push(pid) })
    expect(later.stop()).toEqual([111])
  })

  it('reads a damaged or older file as none', () => {
    dir = mkdtempSync(join(tmpdir(), 'leftovers-'))
    writeFileSync(join(dir, 'studios-running.json'), '{not json')
    const l = createLeftovers(dir, { check: () => true, alive: () => false, kill: () => {} })
    expect(l.stop()).toEqual([])
    writeFileSync(join(dir, 'studios-running.json'), '[111, 222]')
    expect(l.stop()).toEqual([])
  })
})

describe('isStudio', () => {
  it('does not take this test run for a Studio', () => {
    expect(isStudio(process.pid, '/usr/local/bin/clasp-relay')).toBe(false)
    expect(isStudio(process.pid, '')).toBe(false)
  })
})
