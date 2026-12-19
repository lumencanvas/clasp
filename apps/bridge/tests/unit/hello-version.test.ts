import { describe, expect, it } from 'vitest'
import { PROTOCOL_VERSION as fromCore } from '@clasp-to/core'
import { PROTOCOL_VERSION } from '../../electron/ipc/clasp-protocol.js'

describe('HELLO', () => {
  it('says the protocol version of the core', () => {
    expect(PROTOCOL_VERSION).toBe(fromCore)
  })
})
