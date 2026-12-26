import { describe, expect, it } from 'vitest'
import { joinProblem, plainError } from '../../src/lib/plain-error'

describe('plainError', () => {
  it('drops what Electron puts in front of a main-process error', () => {
    expect(plainError("Error invoking remote method 'start-server': Error: Port 7330 is taken by another program."))
      .toBe('Port 7330 is taken by another program.')
  })

  it('keeps a message that has nothing in front', () => {
    expect(plainError('No answer in time')).toBe('No answer in time')
    expect(plainError(undefined)).toBe('')
    expect(plainError('TypeError: x is undefined')).toBe('x is undefined')
  })
})

describe('joinProblem', () => {
  it('says a code is wanted, or not right', () => {
    expect(joinProblem('Authentication failed: Authentication required', false)).toBe('It asks for a code: put the code in Code.')
    expect(joinProblem('Authentication failed: invalid token', true)).toMatch(/did not take the code/)
  })

  it('says when nothing answers, and keeps what it does not know', () => {
    expect(joinProblem('connect ECONNREFUSED 127.0.0.1:7341', false)).toMatch(/Nothing answers/)
    expect(joinProblem('Something odd', false)).toBe('Something odd')
  })
})
