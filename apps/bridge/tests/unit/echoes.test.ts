import { describe, expect, it } from 'vitest'
import { ECHO_WINDOW_MS, createEchoes } from '../../electron/ipc/echoes.js'

describe('createEchoes', () => {
  it('drops each sent value once', () => {
    const echoes = createEchoes()
    echoes.sent('/osc/x', 0.5)
    expect(echoes.isEcho('/osc/x', 0.6)).toBe(false)
    expect(echoes.isEcho('/osc/y', 0.5)).toBe(false)
    expect(echoes.isEcho('/osc/x', 0.5)).toBe(true)
    expect(echoes.isEcho('/osc/x', 0.5)).toBe(false) // someone else's write
  })

  it('compares lists and maps by value, whatever the key order', () => {
    const echoes = createEchoes()
    echoes.sent('/m', { note: 60, on: true })
    echoes.sent('/l', [1, 2])
    expect(echoes.isEcho('/m', { on: true, note: 60 })).toBe(true)
    expect(echoes.isEcho('/l', [2, 1])).toBe(false)
    expect(echoes.isEcho('/l', [1, 2])).toBe(true)
  })

  it('forgets a value that never came back', () => {
    let now = 0
    const echoes = createEchoes(() => now)
    echoes.sent('/osc/x', 1)
    now = ECHO_WINDOW_MS
    expect(echoes.isEcho('/osc/x', 1)).toBe(false)
  })
})
