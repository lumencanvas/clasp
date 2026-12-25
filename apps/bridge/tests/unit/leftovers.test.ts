import { createRequire } from 'node:module'
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { afterEach, describe, expect, it } from 'vitest'

const require = createRequire(import.meta.url)
const { createLeftovers, isStudio } = require('../../electron/ipc/leftovers.js')

let dir = ''
afterEach(() => { if (dir) rmSync(dir, { recursive: true, force: true }) })

describe('createLeftovers', () => {
  it('stops only the Studios still running, once', () => {
    dir = mkdtempSync(join(tmpdir(), 'leftovers-'))
    const killed: number[] = []
    const l = createLeftovers(dir, { check: (pid: number) => pid !== 222, kill: (pid: number) => killed.push(pid) })
    l.remember(111)
    l.remember(222)
    l.remember(333)
    l.forget(333)
    expect(l.stop()).toEqual([111])
    expect(killed).toEqual([111])
    expect(l.stop()).toEqual([])
  })

  it('reads a damaged file as none', () => {
    dir = mkdtempSync(join(tmpdir(), 'leftovers-'))
    writeFileSync(join(dir, 'studios-running.json'), '{not json')
    const l = createLeftovers(dir, { check: () => true, kill: () => {} })
    expect(l.stop()).toEqual([])
  })
})

describe('isStudio', () => {
  it('does not take this test run for a Studio', () => {
    expect(isStudio(process.pid)).toBe(false)
  })
})
