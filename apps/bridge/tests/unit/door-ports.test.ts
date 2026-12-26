import { createRequire } from 'node:module'
import { createSocket } from 'node:dgram'
import { createServer } from 'node:net'
import { describe, expect, it } from 'vitest'

const require = createRequire(import.meta.url)
const { doorsOf, takenDoor } = require('../../electron/ipc/door-ports.js')

describe('the Studio door ports', () => {
  it('reads the doors from the relay arguments', () => {
    const args = ['--host', '127.0.0.1', '--ws-port', '7330', '--mqtt-port', '1883', '--osc-port', '8000', '--console-bind', '127.0.0.1:7380']
    expect(doorsOf(args)).toEqual([
      { name: 'MQTT door', port: 1883, udp: false },
      { name: 'OSC door', port: 8000, udp: true },
      { name: 'console', port: 7380, udp: false },
    ])
  })

  it('finds a TCP door another program answers on', async () => {
    const server = createServer().listen(0, '127.0.0.1')
    await new Promise((r) => server.once('listening', r))
    const port = (server.address() as any).port
    try {
      expect(await takenDoor(['--mqtt-port', String(port)])).toMatchObject({ name: 'MQTT door', port })
    } finally {
      server.close()
    }
  })

  it('finds a UDP door another program holds', async () => {
    const socket = createSocket('udp4')
    await new Promise<void>((r) => socket.bind(0, '127.0.0.1', () => r()))
    const port = socket.address().port
    try {
      expect(await takenDoor(['--osc-port', String(port)])).toMatchObject({ name: 'OSC door', port })
    } finally {
      socket.close()
    }
    // Free again once it is closed.
    expect(await takenDoor(['--osc-port', String(port)])).toBeNull()
  })
})
