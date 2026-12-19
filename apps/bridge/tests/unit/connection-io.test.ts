import { readdirSync, readFileSync } from 'node:fs'
import path from 'node:path'
import { describe, expect, it } from 'vitest'
import {
  DEFAULT_NAMESPACES, addressProblem, directionOf, namespaceOf, outputTarget, underNamespace,
} from '../../electron/ipc/connection-io.js'
import { defaultNamespaces } from '../../src/lib/signal-address'
import {
  sacnBridgeSpec, socketIoBridgeConfig, socketIoUrl, webSocketAddr,
} from '../../electron/ipc/protocols.js'

const receivesOnly = { target: 'clasp', target_addr: 'internal' }

describe('outputTarget', () => {
  it('makes the form output the bridge output', () => {
    expect(outputTarget({ type: 'osc', outputAddress: '10.0.0.2:8000' }))
      .toEqual({ target: 'osc', target_addr: '10.0.0.2:8000' })
    expect(outputTarget({ type: 'osc', outputAddress: 'localhost:8000' }).target_addr).toBe('127.0.0.1:8000')
    expect(outputTarget({ type: 'artnet', outputAddress: '10.0.0.5' }))
      .toEqual({ target: 'artnet', target_addr: '10.0.0.5:6454' })
    expect(outputTarget({ type: 'midi', outputPort: 'Synth' })).toEqual({ target: 'midi', target_addr: 'Synth' })
    expect(outputTarget({ type: 'osc', outputAddress: '[::1]:9' }).target_addr).toBe('[::1]:9')
  })

  it('receives only without one', () => {
    for (const type of ['osc', 'artnet', 'midi']) expect(outputTarget({ type })).toEqual(receivesOnly)
  })

  it('refuses what the bridge could not send to', () => {
    for (const outputAddress of ['stage.local:8000', '10.0.0.2', '10.0.0.2:0', '10.0.0.2:x']) {
      expect(() => outputTarget({ type: 'osc', outputAddress })).toThrow(/must be an IP address/)
    }
  })
})

describe('directionOf', () => {
  it('follows the output, the sACN mode and what the protocol can do', () => {
    expect(directionOf({ type: 'osc' })).toEqual({ input: true, output: false })
    expect(directionOf({ type: 'osc', outputAddress: '1.2.3.4:5' }).output).toBe(true)
    expect(directionOf({ type: 'sacn' })).toEqual({ input: true, output: false })
    expect(directionOf({ type: 'sacn', mode: 'sender' })).toEqual({ input: false, output: true })
    expect(directionOf({ type: 'sacn', mode: 'bidirectional' })).toEqual({ input: true, output: true })
    expect(directionOf({ type: 'dmx' })).toEqual({ input: false, output: true })
    expect(directionOf({ type: 'mqtt' })).toEqual({ input: true, output: true })
  })
})

describe('namespaces', () => {
  it('read the form as the service does', () => {
    expect(namespaceOf({ type: 'websocket' })).toBe('/ws')
    expect(namespaceOf({ type: 'osc', namespace: 'stage/osc/' })).toBe('/stage/osc')
    expect(namespaceOf({ type: 'osc', namespace: '/' })).toBe('/osc')
    expect(namespaceOf({ type: 'socketio', namespace: '/chat' })).toBe('/socketio')
    expect(underNamespace('/osc', 'x')).toBe('/osc/x')
    expect(underNamespace('/osc', '/osc1/x')).toBe('/osc/osc1/x')
    expect(defaultNamespaces).toEqual(DEFAULT_NAMESPACES)
  })

  it('know the addresses a bridge would ignore', () => {
    expect(addressProblem({ type: 'artnet' }, '/artnet/0/1')).toBeNull()
    expect(addressProblem({ type: 'artnet' }, '/artnet/0/513')).toMatch(/channel/)
    expect(addressProblem({ type: 'dmx' }, '/dmx/test')).toMatch(/universe/)
    expect(addressProblem({ type: 'midi' }, '/midi/ch/0/cc/7')).toBeNull()
    expect(addressProblem({ type: 'midi' }, '/midi/test')).toMatch(/MIDI address/)
  })
})

describe('the forms', () => {
  it('pass the sACN mode, the WebSocket and Socket.IO host, and the Socket.IO token', () => {
    expect(sacnBridgeSpec({ mode: 'sender' }).config.mode).toBe('sender')
    expect(webSocketAddr({ host: '127.0.0.1', port: 8081 })).toBe('127.0.0.1:8081')
    expect(webSocketAddr({ address: '0.0.0.0:9090' })).toBe('0.0.0.0:9090')
    expect(webSocketAddr({ host: 'wss://example.org/x' })).toBe('wss://example.org/x')
    expect(socketIoUrl({ host: 'chat.example', port: 3002 })).toBe('http://chat.example:3002')
    expect(socketIoBridgeConfig({ token: 't' })).toEqual({ auth: { token: 't' } })
  })

  it('have no field that nothing in electron/ reads', () => {
    const root = path.resolve(__dirname, '../..')
    const read = (dir: string, ext: string) => readdirSync(path.join(root, dir))
      .filter((f) => f.endsWith(ext))
      .map((f) => [f, readFileSync(path.join(root, dir, f), 'utf8')] as const)
    const electron = read('electron/ipc', '.js').map(([, text]) => text).join('\n')
    const unread = read('src/components/forms', 'Form.vue').flatMap(([file, text]) =>
      [...text.matchAll(/update\('(\w+)'/g)]
        .filter(([, field]) => !new RegExp(`\\b(config|c)\\.${field}\\b`).test(electron))
        .map(([, field]) => `${file}: ${field}`))
    expect(unread).toEqual([])
  })
})
