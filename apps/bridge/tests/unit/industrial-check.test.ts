import { describe, expect, it } from 'vitest'
import { readDevice } from '../../src/lib/patch-check'
import { missingSecrets, parsePatchFile, toPatchFile } from '../../src/lib/patch-file'
import type { Connection } from '../../src/lib/types'

const plc = {
  id: 'p1', protocol: 'opcua', type: 'opcua', name: 'Plant SCADA', host: 'opc.tcp://10.0.0.7:4840',
  namespace: '/opcua/plant', writes: true, intervalMs: 250,
  device: {
    username: 'op', password: 'hunter2', security_policy: 'Basic256Sha256', groups: { fast: 100 }, evil: { a: 'x' },
    // Whom to trust, where certificates go and where the device publishes
    // are this computer's to say.
    trust: 'any', pki_dir: '/etc', tls_ca: '/etc/passwd', namespace: '/s7/local-plc', points: [], interval_ms: 1, writes: true,
  },
  points: [
    { name: 'temp', source: 'ns=2;s=Temp', unit: 'C', range: [0, 300], scale: { gain: 0.1 } },
    { name: 'setpoint', source: 'ns=2;s=SP', access: 'readwrite', scale: { raw: [0, 4095], eng: [0, 100] } },
    { name: 7, source: 'x' },
    { name: 'bad', source: 'ns=2;s=B', range: [1, 'x'] },
  ],
}

describe('an industrial device from a file', () => {
  it('keeps its points and options in the shapes the gateway reads', () => {
    const d = readDevice(plc)!
    expect(d.points).toEqual([
      { name: 'temp', source: 'ns=2;s=Temp', unit: 'C', range: [0, 300], scale: { gain: 0.1 } },
      { name: 'setpoint', source: 'ns=2;s=SP', access: 'readwrite', scale: { raw: [0, 4095], eng: [0, 100] } },
      { name: 'bad', source: 'ns=2;s=B' },
    ])
    expect(d.intervalMs).toBe(250)
    expect(d.device).toEqual({ username: 'op', security_policy: 'Basic256Sha256', groups: { fast: 100 } })
  })

  it('never has writes on: a person here turns them on', () => {
    expect(readDevice(plc)!.writes).toBe(false)
    const text = JSON.stringify({ patch: 1, devices: [plc, { ...plc, id: 'p2', name: 'Line 2', writes: false }] })
    const file = parsePatchFile(text)
    if ('error' in file) throw new Error(file.error)
    expect(file.devices.map((d) => d.writes)).toEqual([false, false])
    expect(file.writesOff).toEqual(['Plant SCADA'])
  })

  it('is saved without its password, which is asked for again', () => {
    const file = toPatchFile({ app: 't', connections: [plc as unknown as Connection], extras: [], names: {}, jacks: {}, routes: [] })
    expect(JSON.stringify(file)).not.toContain('hunter2')
    expect(file.devices[0].device).toMatchObject({ username: 'op' })
    expect(missingSecrets(file.devices[0])).toEqual(['password'])
  })
})

describe('options a file never sets', () => {
  it('leaves out files and bus commands, and says so', () => {
    const bay = {
      id: 'b1', protocol: 'iec61850', type: 'iec61850', name: 'Bay', host: '10.0.0.9',
      device: { files: '/', files_to: '/Users/x/Library/LaunchAgents', capture: '/tmp/a.pcap', logs: ['LD/LLN0$LG$l'] },
    }
    const bus = { id: 'c1', protocol: 'canopen', type: 'canopen', name: 'Drives', host: 'can0', device: { start: true, sync_ms: 10 } }
    const d = readDevice(bay)!
    expect(d.device).toEqual({ logs: ['LD/LLN0$LG$l'] })
    expect(readDevice(bus)!.device).toEqual({})
    const parsed = parsePatchFile(JSON.stringify({ patch: 1, devices: [bay, bus] })) as any
    expect(parsed.leftOut).toEqual(['Bay: files', 'Bay: files_to', 'Bay: capture', 'Drives: start', 'Drives: sync_ms'])
  })
})
