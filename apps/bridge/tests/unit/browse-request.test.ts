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

  it('looks through a BACnet device at its address and port', () => {
    const form = { type: 'bacnet', host: '10.0.0.40', port: 47809, points: [] }
    expect(browseRequest(form, 'AV1')).toMatchObject({ protocol: 'bacnet', addr: '10.0.0.40:47809', at: 'AV1' })
  })

  it('looks through an M-Bus at its level converter or gateway', () => {
    const form = { type: 'mbus', serialPort: '/dev/ttyUSB0', points: [] }
    expect(browseRequest(form, 'search')).toMatchObject({ protocol: 'mbus', addr: '/dev/ttyUSB0', at: 'search' })
    const gateway = { type: 'mbus', mbusVia: 'tcp', host: '10.0.0.5', port: 10001 }
    expect(browseRequest(gateway, '12345678')).toMatchObject({ addr: 'tcp://10.0.0.5:10001', at: '12345678' })
  })

  it('looks through a CANopen network at its adapter', () => {
    const form = { type: 'canopen', canVia: 'socketcan', host: 'can0', points: [] }
    expect(browseRequest(form, '5')).toMatchObject({ protocol: 'canopen', addr: 'socketcan:can0', at: '5' })
  })

  it('looks through an IEC 61850 IED on port 102', () => {
    const form = { type: 'iec61850', host: '10.0.0.31', port: 102, points: [] }
    expect(browseRequest(form, 'BAY1LD0')).toMatchObject({ protocol: 'iec61850', addr: '10.0.0.31:102', at: 'BAY1LD0' })
  })

  it('listens for GOOSE on an interface, or in a capture file', () => {
    const form = { type: 'iec61850-goose', host: 'eth1', points: [{ name: 'x', source: 'LD0/LLN0$GO$gcbTrip[0]' }] }
    expect(browseRequest(form, 'LD0/LLN0$GO$gcbTrip')).toMatchObject({ protocol: 'iec61850-goose', addr: 'eth1', at: 'LD0/LLN0$GO$gcbTrip' })
    const capture = browseRequest({ type: 'iec61850-goose', host: 'eth1', device: { capture: '/tmp/station.pcap' } }, '')
    expect(capture).toMatchObject({ addr: '', options: { capture: '/tmp/station.pcap' } })
  })

  it('refuses a device that cannot be looked through, or has no address', () => {
    expect(() => browseRequest({ type: 's7', host: '10.0.0.7' })).toThrow(/OPC UA server, a Logix controller, a TwinCAT PLC, a BACnet device, an M-Bus, a CANopen network, an IEC 61850 IED or a station bus's GOOSE/)
    expect(() => browseRequest({ type: 'opcua' })).toThrow(/address/)
  })
})
