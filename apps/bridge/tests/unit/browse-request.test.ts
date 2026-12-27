import { createRequire } from 'node:module'
import { describe, expect, it } from 'vitest'

// The module reaches `electron`, which only exists inside the app.
const require = createRequire(import.meta.url)
const id = require.resolve('electron')
require.cache[id] = { id, filename: id, loaded: true, exports: { app: {}, ipcMain: { handle() {} } } } as any
const { browseRequest } = require('../../electron/ipc/browse.js')

describe('browseRequest', () => {
  it("looks with the settings the bridge would start with", () => {
    const form = {
      type: 'logix', host: '10.0.0.9', namespace: '/logix/line', device: { slot: 2 },
      points: [{ name: 'speed', source: 'Speed' }],
    }
    expect(browseRequest(form, 'Pump')).toEqual({
      protocol: 'logix',
      addr: '10.0.0.9',
      options: { slot: 2, points: form.points, writes: false, namespace: '/logix/line' },
      at: 'Pump',
    })
  })

  it('refuses a device that cannot be looked through, or has no address', () => {
    expect(() => browseRequest({ type: 's7', host: '10.0.0.7' })).toThrow(/OPC UA server or a Logix/)
    expect(() => browseRequest({ type: 'opcua' })).toThrow(/address/)
  })
})
