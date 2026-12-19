/** The exported commands, run by the real `clasp` in a shell. */
import { spawn } from 'node:child_process'
import { createRequire } from 'node:module'
import { afterAll, beforeAll, describe, expect, it } from 'vitest'
import { binaries, oscAddress, oscFloat, startRouter, udp, until } from './harness'

const require = createRequire(import.meta.url)
const { exportCommands } = require('../../electron/ipc/cli-export.js')
const ROUTER = 7612
const DEVICE = 7613
const BROKER = 7619 // nothing listens: the bridge keeps trying

const base = { routerId: 'r' }
const connections = [
  { ...base, type: 'osc', name: "Bob's OSC", bind: '127.0.0.1', port: 7614, outputAddress: `127.0.0.1:${DEVICE}`, namespace: 'stage' },
  { ...base, type: 'artnet', name: 'Art-Net', host: '127.0.0.1', port: 7615, subnet: 1, universe: 2 },
  { ...base, type: 'sacn', name: 'sACN', host: '127.0.0.1', port: 7616, universes: [1, 2], multicast: false, sourceName: 'Desk; echo no' },
  { ...base, type: 'websocket', name: 'WebSocket', host: '127.0.0.1', port: 7617 },
  { ...base, type: 'http', name: 'HTTP', host: '127.0.0.1', port: 7618, authToken: 'SECRET1' },
  { ...base, type: 'mqtt', name: 'MQTT', host: '127.0.0.1', port: BROKER, topics: ['a/#', 'b/+'], clientId: '123', authEnabled: true, username: 'me', password: 'SECRET2' },
  { ...base, type: 'socketio', name: 'Socket.IO', host: '127.0.0.1', port: BROKER, token: 'SECRET3' },
  { ...base, type: 'dmx', name: 'DMX', serialPort: '/dev/none', dmxInterface: 'virtual' },
  { ...base, type: 'midi', name: 'MIDI' },
]
const routers = [{ id: 'r', name: 'Router', address: `0.0.0.0:${ROUTER}` }]
const { cli } = exportCommands({ routers, connections })
const commandFor = (type: string) => cli.split('\n').find((l: string) => l.startsWith(`clasp bridge -b ${type} `))!

describe.skipIf(!binaries)('exported clasp bridge commands', () => {
  let stopRouter: () => Promise<void>
  let device: Awaited<ReturnType<typeof udp>>
  beforeAll(async () => {
    stopRouter = await startRouter(ROUTER)
    device = await udp(DEVICE)
  })
  afterAll(async () => {
    device?.close()
    await stopRouter?.()
  })

  async function running(type: string, check: () => Promise<void> | void = () => {}) {
    let output = ''
    const proc = spawn('/bin/sh', ['-c', `exec ${commandFor(type)}`], {
      env: { ...process.env, PATH: `${binaries}:${process.env.PATH}` },
    })
    proc.stdout.on('data', (d) => (output += d))
    proc.stderr.on('data', (d) => (output += d))
    try {
      // Socket.IO connects first; getting as far as its server is enough.
      await until(() => /Forwarding \/\S+\*\*|Socket\.IO connect failed/.test(output), `${type} to run`).catch((e) => {
        throw new Error(`${e.message}: ${commandFor(type)}\n${output}`)
      })
      await check()
    } finally {
      proc.kill()
    }
    return output
  }

  it.each(connections.map((c) => c.type).filter((t) => t !== 'osc'))('starts %s', async (type) => {
    await running(type)
  })

  it('carries OSC both ways as the connection did', async () => {
    const { Clasp } = require('@clasp-to/core')
    const client = new Clasp(`ws://127.0.0.1:${ROUTER}`)
    await client.connect()
    const seen: string[] = []
    client.on('/**', (_: any, address: string) => seen.push(address))
    await running('osc', async () => {
      device.send(oscFloat('/in', 1), 7614)
      await until(() => seen.includes('/stage/in'), 'the input')
      client.set('/stage/out', 1)
      await until(() => device.packets.some((p) => oscAddress(p) === '/out'), 'the output')
    })
    client.close()
  })
})
