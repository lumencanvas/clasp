import { describe, expect, it } from 'vitest'
import { reachOf } from '../../src/lib/reach'
import { problemOf } from '../../src/lib/device-help'
import { lanAddresses } from '../../src/composables/useNetwork'

const LAN = ['192.168.1.20']

describe('reachOf', () => {
  it('tells a tablet the computer address and port', () => {
    const r = reachOf('osc', 'in', { bind: '0.0.0.0', port: 9000 }, LAN)!
    expect(r.lines).toEqual([{ label: 'Host', value: '192.168.1.20' }, { label: 'Port', value: '9000' }])
    expect(r.warn).toBeUndefined()
  })

  it('warns when only this computer can reach it', () => {
    const r = reachOf('websocket', 'in', { mode: 'server', host: '127.0.0.1', port: 8080 }, LAN)!
    expect(r.lines).toEqual([{ label: 'URL', value: 'ws://127.0.0.1:8080' }])
    expect(r.warn).toMatch(/Only apps on this computer/)
  })

  it('shows the webhook URL and the token header', () => {
    const r = reachOf('http', 'in', { host: '0.0.0.0', port: 3000, basePath: '/api/', authToken: 'abc' }, LAN)!
    expect(r.lines).toEqual([
      { label: 'URL', value: 'http://192.168.1.20:3000/api/your-name' },
      { label: 'Header', value: 'Authorization: Bearer abc', secret: true },
    ])
    expect(r.warn).toBeUndefined()
  })

  it('says a webhook on the network needs a token', () => {
    expect(reachOf('http', 'in', { host: '0.0.0.0', port: 3000 }, LAN)!.warn).toMatch(/needs a token/)
  })

  it('names the broker and topics for a sensor', () => {
    const r = reachOf('mqtt', 'in', { host: 'ha.local', port: 1883, topics: ['home/#'] }, LAN)!
    expect(r.lines).toEqual([{ label: 'Broker', value: 'ha.local:1883' }, { label: 'Topics', value: 'home/#' }])
  })

  it('falls back to this computer with no network', () => {
    expect(reachOf('osc', 'in', { port: 9000 }, [])!.lines[0].value).toBe('127.0.0.1')
  })

  it('brackets an IPv6 host', () => {
    expect(reachOf('websocket', 'in', { host: '::', port: 1 }, ['fe80::1'])!.lines[0].value).toBe('ws://[fe80::1]:1')
  })
})

describe('problemOf', () => {
  it('turns a taken port into plain words', () => {
    expect(problemOf('osc', 'Bind failed: Address already in use (os error 48) on 0.0.0.0:9000').title).toBe('Port 9000 is taken')
  })
  it('names a missing broker', () => {
    expect(problemOf('mqtt', 'Cannot reach the MQTT broker at localhost:1883: Connection refused').title).toBe('No MQTT broker answers')
  })
  it('has a fallback', () => {
    expect(problemOf('osc', 'something odd').title).toBe('It stopped working')
  })
})

describe('lanAddresses', () => {
  it('puts Wi-Fi first and leaves out loopback, link-local and tunnels last', () => {
    expect(
      lanAddresses([
        { name: 'utun3', address: '10.8.0.2' },
        { name: 'lo0', address: '127.0.0.1', internal: true },
        { name: 'en5', address: '169.254.3.3' },
        { name: 'en0', address: '192.168.1.20' },
        { name: 'all', address: '0.0.0.0' },
      ])
    ).toEqual(['192.168.1.20', '10.8.0.2'])
  })
})
