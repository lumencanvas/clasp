import { createRequire } from 'node:module'
import { describe, expect, it } from 'vitest'

const require = createRequire(import.meta.url)
const { parseLogLine } = require('../../electron/ipc/log-line.js')

describe('parseLogLine', () => {
  it('reads the level of a coloured tracing line and drops its timestamp', () => {
    const raw = '\x1b[2m2026-12-25T21:19:02.203857Z\x1b[0m \x1b[32m INFO\x1b[0m \x1b[2mclasp_router::router::serve\x1b[0m\x1b[2m:\x1b[0m Router accepting connections'
    expect(parseLogLine(raw)).toEqual({ level: 'info', message: 'clasp_router::router::serve: Router accepting connections' })
    expect(parseLogLine('2026-12-25T21:19:02Z  WARN relay: OSC has no auth').level).toBe('warning')
    expect(parseLogLine('2026-12-25T21:19:02Z ERROR relay: bind failed').level).toBe('error')
  })

  it('guesses from words when a line has no level', () => {
    expect(parseLogLine("thread 'main' panicked at src/x.rs").level).toBe('error')
    expect(parseLogLine('Listening on 127.0.0.1:7330').level).toBe('info')
  })
})
