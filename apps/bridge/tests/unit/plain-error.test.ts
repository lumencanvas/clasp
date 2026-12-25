import { describe, expect, it } from 'vitest'
import { plainError } from '../../src/lib/plain-error'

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
