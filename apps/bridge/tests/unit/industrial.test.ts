import { describe, expect, it } from 'vitest'
import { bridgeSpec } from '../../electron/ipc/bridge-spec.js'
import { addressProblem, directionOf } from '../../electron/ipc/connection-io.js'
import { INDUSTRIAL, sendsHeldValues } from '../../electron/ipc/industrial.js'
import { INDUSTRIAL as APP_INDUSTRIAL, receives, sends } from '../../src/lib/patch-model'

const press = {
  type: 's7',
  name: 'Press 1',
  host: '10.0.0.7',
  namespace: '/s7/press-1',
  device: { rack: 0, slot: 1 },
  intervalMs: 250,
  points: [
    { name: 'temp', source: 'DB1.DBD0', type: 'real', unit: 'C' },
    { name: 'setpoint', source: 'DB1.DBD4', type: 'real', access: 'readwrite', range: [0, 300] },
    { name: 'run', address: 'cmd/run', source: 'M0.0', access: 'rw' },
  ],
}

describe('industrial connections', () => {
  it('become a gateway on the router with their points, options and writes', () => {
    const { request, log } = bridgeSpec({ ...press, writes: true })
    expect(request).toEqual({
      source: 's7',
      source_addr: '10.0.0.7',
      target: 'clasp',
      target_addr: 'internal',
      config: {
        rack: 0,
        slot: 1,
        points: press.points,
        writes: true,
        interval_ms: 250,
        namespace: '/s7/press-1',
      },
    })
    expect(log).toBe('S7 10.0.0.7, 3 points, writes on')
  })

  it('give a BACnet device its priority and changes of value', () => {
    const { request, log } = bridgeSpec({
      type: 'bacnet',
      name: 'AHU 1',
      host: '10.0.0.40',
      port: 47809,
      namespace: '/bacnet/ahu-1',
      device: { device_id: 1001, priority: 8, cov: true },
      points: [{ name: 'setpoint', source: 'AV1', access: 'readwrite' }],
      writes: true,
    })
    expect(request.source).toBe('bacnet')
    expect(request.source_addr).toBe('10.0.0.40:47809')
    expect(request.config).toMatchObject({ device_id: 1001, priority: 8, cov: true, writes: true })
    expect(log).toBe('BACnet 10.0.0.40:47809, 1 point, writes on')
  })

  it('have a TwinCAT PLC send its changes', () => {
    const { request } = bridgeSpec({
      type: 'ads',
      name: 'Line',
      host: '10.0.0.5',
      namespace: '/ads/line',
      device: { target_net_id: '5.80.201.7.1.1', notify: true },
      points: [{ name: 'temp', source: 'MAIN.fTemp' }],
    })
    expect(request.source).toBe('ads')
    expect(request.config).toMatchObject({ target_net_id: '5.80.201.7.1.1', notify: true, writes: false })
  })

  it('keep writes off unless they are turned on', () => {
    expect(bridgeSpec(press).request.config.writes).toBe(false)
  })

  it('give each protocol its address', () => {
    expect(bridgeSpec({ type: 'modbus', host: '10.0.0.9', port: 5020 }).request.source_addr).toBe('10.0.0.9:5020')
    expect(bridgeSpec({ type: 'opcua', host: 'opc.tcp://10.0.0.7:4840' }).request.source_addr).toBe('opc.tcp://10.0.0.7:4840')
    expect(bridgeSpec({ type: 'modbus-rtu', serialPort: '/dev/ttyUSB0' }).request.source_addr).toBe('/dev/ttyUSB0')
    expect(() => bridgeSpec({ type: 'logix' })).toThrow(/address/)
    expect(() => bridgeSpec({ type: 'modbus-rtu' })).toThrow(/serial port/)
  })

  it('give a Sparkplug host no points: its edge nodes say theirs', () => {
    const { config } = bridgeSpec({ type: 'sparkplug', host: '10.0.0.3:1883', points: [], intervalMs: 100 }).request
    expect(config).not.toHaveProperty('points')
    expect(config).not.toHaveProperty('interval_ms')
  })

  it('give a gateway on a broker no points: it learns them', () => {
    for (const type of ['zigbee2mqtt', 'zwave-js-ui', 'chirpstack', 'ttn']) {
      const { request } = bridgeSpec({ type, host: 'localhost', port: 1883, points: [{ name: 'x', source: 'y' }], intervalMs: 100, device: { username: 'u' } })
      expect(request.source_addr).toBe('localhost:1883')
      expect(request.config).not.toHaveProperty('points')
      expect(request.config).not.toHaveProperty('interval_ms')
      expect(request.config).toMatchObject({ username: 'u', writes: false })
    }
    const ttn = bridgeSpec({ type: 'ttn', host: 'mqtts://eu1.cloud.thethings.network', device: { username: 'farm@ttn' } }).request
    expect(ttn.source_addr).toBe('mqtts://eu1.cloud.thethings.network')
    expect(() => bridgeSpec({ type: 'zigbee2mqtt' })).toThrow(/broker's address/)
    // MC protocol has no standard port.
    expect(() => bridgeSpec({ type: 'melsec', host: '10.0.0.9' })).toThrow(/port the PLC opens/)
    expect(bridgeSpec({ type: 'melsec', host: '10.0.0.9', port: 5000 }).request.source_addr).toBe('10.0.0.9:5000')
    expect(bridgeSpec({ type: 'melsec', host: '10.0.0.9:5002' }).request.source_addr).toBe('10.0.0.9:5002')
    // FINS takes its standard port when none is given.
    expect(bridgeSpec({ type: 'fins', host: '10.0.0.9' }).request.source_addr).toBe('10.0.0.9')
  })

  it('reach a KNX bus through an interface, or by routing with no address', () => {
    const { request } = bridgeSpec({ type: 'knx', host: '10.0.0.40', port: 3671, points: [{ name: 'lamp', source: '1/1/1 1.001', access: 'readwrite' }], writes: true })
    expect(request.source_addr).toBe('10.0.0.40:3671')
    expect(request.config).toMatchObject({ writes: true, points: [{ name: 'lamp', source: '1/1/1 1.001' }] })
    expect(bridgeSpec({ type: 'knx', device: { connection: 'routing' } }).request.source_addr).toBe('')
    expect(bridgeSpec({ type: 'knx', host: '192.168.1.5', port: 3671, device: { connection: 'routing' } }).request.source_addr).toBe('192.168.1.5')
    expect(() => bridgeSpec({ type: 'knx' })).toThrow(/KNX IP interface/)
  })

  it('reach an IEC 104 outstation on its port, with commands and no poll interval', () => {
    const { request } = bridgeSpec({ type: 'iec104', host: '10.0.0.30', port: 2404, intervalMs: 500, writes: true, points: [{ name: 'trip', source: '5000 single sbo', access: 'write' }], device: { common_address: 3 } })
    expect(request.source_addr).toBe('10.0.0.30:2404')
    expect(request.config).toMatchObject({ writes: true, common_address: 3, points: [{ name: 'trip', source: '5000 single sbo' }] })
    expect(request.config.interval_ms).toBeUndefined()
    expect(() => bridgeSpec({ type: 'iec104' })).toThrow(/outstation/)
    // KNX telegrams arrive by themselves too.
    expect(bridgeSpec({ type: 'knx', host: '10.0.0.40', intervalMs: 500 }).request.config.interval_ms).toBeUndefined()
  })

  it('reach an IEC 61850 IED on port 102, with its reports, controls and a poll interval for the rest', () => {
    const { request } = bridgeSpec({
      type: 'iec61850', host: '10.0.0.31', port: 102, intervalMs: 500, writes: true,
      points: [{ name: 'power', source: 'LD0/MMXU1.TotW.mag.f[MX]' }, { name: 'close', source: 'LD0/CSWI1.Pos[CO]', access: 'write' }],
      device: { reports: ['LD0/LLN0$BR$brcb01'], origin: 'station' },
    })
    expect(request.source_addr).toBe('10.0.0.31:102')
    expect(request.config).toMatchObject({ writes: true, interval_ms: 500, reports: ['LD0/LLN0$BR$brcb01'], origin: 'station', points: [{ name: 'power' }, { name: 'close', access: 'write' }] })
    expect(() => bridgeSpec({ type: 'iec61850' })).toThrow(/IED/)
  })

  it('reach a CAN bus through an adapter, SocketCAN or a serial server, with the DBC file', () => {
    const dbc = 'BO_ 256 EngineData: 8 ECU\n SG_ EngineSpeed : 0|16@1+ (0.25,0) [0|16383.75] "rpm" Gateway\n'
    const { request } = bridgeSpec({ type: 'can', serialPort: '/dev/ttyACM0', intervalMs: 500, device: { dbc, bitrate: 250000 }, points: [{ name: 'rpm', source: 'EngineData.EngineSpeed' }] })
    expect(request.source_addr).toBe('/dev/ttyACM0')
    expect(request.config).toMatchObject({ dbc, bitrate: 250000, points: [{ name: 'rpm' }] })
    expect(request.config.interval_ms).toBeUndefined()
    expect(bridgeSpec({ type: 'can', canVia: 'socketcan', host: 'can0' }).request.source_addr).toBe('socketcan:can0')
    expect(bridgeSpec({ type: 'can', canVia: 'tcp', host: '10.0.0.5', port: 4001 }).request.source_addr).toBe('tcp://10.0.0.5:4001')
    expect(() => bridgeSpec({ type: 'can' })).toThrow(/serial port/)
    expect(() => bridgeSpec({ type: 'can', canVia: 'tcp', host: '10.0.0.5' })).toThrow(/port/)
  })

  it('reach a J1939 bus the same ways, with its own address and request period', () => {
    const { request } = bridgeSpec({ type: 'j1939', canVia: 'socketcan', host: 'can0', intervalMs: 500, device: { address: 250, request_s: 30 }, points: [{ name: 'dm1', source: 'DM1' }] })
    expect(request.source).toBe('j1939')
    expect(request.source_addr).toBe('socketcan:can0')
    expect(request.config).toMatchObject({ address: 250, request_s: 30, points: [{ source: 'DM1' }] })
    expect(request.config.interval_ms).toBeUndefined()
    expect(bridgeSpec({ type: 'j1939', serialPort: '/dev/ttyACM0' }).request.source_addr).toBe('/dev/ttyACM0')
  })

  it('reach a CANopen network as a CAN bus, read on a schedule, with writes when on', () => {
    const points = [{ name: 'out', source: '5 6200.1', type: 'uint8', access: 'readwrite' }]
    const { request } = bridgeSpec({ type: 'canopen', canVia: 'tcp', host: '10.0.0.5', port: 4001, intervalMs: 250, writes: true, device: { bitrate: 125000, start: true, eds: '[1000]' }, points })
    expect(request.source).toBe('canopen')
    expect(request.source_addr).toBe('tcp://10.0.0.5:4001')
    expect(request.config).toMatchObject({ bitrate: 125000, start: true, eds: '[1000]', interval_ms: 250, writes: true, points: [{ source: '5 6200.1' }] })
    expect(bridgeSpec({ type: 'canopen', serialPort: '/dev/ttyACM0' }).request.source_addr).toBe('/dev/ttyACM0')
    expect(() => bridgeSpec({ type: 'canopen' })).toThrow(/serial port/)
    expect(addressProblem({ type: 'canopen', writes: true, points }, '/canopen/out')).toBeNull()
    expect(addressProblem({ type: 'canopen', writes: false, points }, '/canopen/out')).toMatch(/only reads/)
  })

  it('reach an M-Bus through a level converter or a gateway, and never write to it', () => {
    const points = [{ name: 'heat', source: '5 energy', access: 'readwrite' }]
    const { request } = bridgeSpec({ type: 'mbus', serialPort: '/dev/ttyUSB0', intervalMs: 60000, writes: true, device: { baud: 9600 }, points })
    expect(request.source).toBe('mbus')
    expect(request.source_addr).toBe('/dev/ttyUSB0')
    expect(request.config).toMatchObject({ baud: 9600, interval_ms: 60000, writes: false, points: [{ source: '5 energy' }] })
    expect(bridgeSpec({ type: 'mbus', mbusVia: 'tcp', host: '10.0.0.5', port: 10001 }).request.source_addr).toBe('tcp://10.0.0.5:10001')
    expect(bridgeSpec({ type: 'mbus', mbusVia: 'tcp', host: 'tcp://10.0.0.5:4003' }).request.source_addr).toBe('tcp://10.0.0.5:4003')
    expect(() => bridgeSpec({ type: 'mbus', mbusVia: 'tcp', host: '10.0.0.5' })).toThrow(/port/)
    expect(() => bridgeSpec({ type: 'mbus' })).toThrow(/serial port/)
    expect(addressProblem({ type: 'mbus', writes: true, points }, '/mbus/heat')).toMatch(/only reads/)
  })

  it('read an MTConnect agent on a schedule, with no points and no writes', () => {
    const { request } = bridgeSpec({ type: 'mtconnect', host: 'http://10.0.0.20', port: 5000, intervalMs: 500, points: [], device: { devices: ['VMC'] } })
    expect(request.source_addr).toBe('http://10.0.0.20:5000')
    expect(request.config).not.toHaveProperty('points')
    expect(request.config).toMatchObject({ interval_ms: 500, writes: false, devices: ['VMC'] })
    const streamed = bridgeSpec({ type: 'mtconnect', host: 'agent', port: 5000, device: { stream: true } })
    expect(streamed.request.config).toMatchObject({ stream: true })
    // A URL naming a device takes the port before the device.
    expect(bridgeSpec({ type: 'mtconnect', host: 'agent/VMC', port: 5000 }).request.source_addr).toBe('agent:5000/VMC')
    expect(bridgeSpec({ type: 'mtconnect', host: 'agent:5001', port: 5000 }).request.source_addr).toBe('agent:5001')
    expect(() => bridgeSpec({ type: 'mtconnect' })).toThrow(/agent's address/)
    expect(addressProblem({ type: 'mtconnect', writes: true }, '/mtconnect/VMC/Xact')).toMatch(/only reads/)
  })

  it('hear OPC UA PubSub on UDP or a broker, with no points and never writes', () => {
    const { request } = bridgeSpec({ type: 'opcua-pubsub', writes: true, points: [{ name: 'x', source: 'y' }], device: { publishers: ['7'] } })
    expect(request.source).toBe('opcua-pubsub')
    // The common group and port when nothing is given.
    expect(request.source_addr).toBe('opc.udp://239.0.0.1:4840')
    expect(request.config).not.toHaveProperty('points')
    expect(request.config).not.toHaveProperty('interval_ms')
    expect(request.config).toMatchObject({ writes: false, publishers: ['7'] })
    expect(bridgeSpec({ type: 'opcua-pubsub', host: '0.0.0.0', port: 4841 }).request.source_addr).toBe('opc.udp://0.0.0.0:4841')
    expect(bridgeSpec({ type: 'opcua-pubsub', host: 'opc.udp://224.0.0.22:4840', port: 9 }).request.source_addr).toBe('opc.udp://224.0.0.22:4840')
    expect(bridgeSpec({ type: 'opcua-pubsub', pubsubVia: 'broker', host: '10.0.0.5' }).request.source_addr).toBe('mqtt://10.0.0.5')
    expect(bridgeSpec({ type: 'opcua-pubsub', pubsubVia: 'broker', host: 'mqtts://broker.local', port: 8884 }).request.source_addr).toBe('mqtts://broker.local:8884')
    expect(bridgeSpec({ type: 'opcua-pubsub', pubsubVia: 'broker', host: 'broker:1884', port: 1883 }).request.source_addr).toBe('mqtt://broker:1884')
    expect(() => bridgeSpec({ type: 'opcua-pubsub', pubsubVia: 'broker' })).toThrow(/broker's address/)
    expect(addressProblem({ type: 'opcua-pubsub', writes: true }, '/pubsub/7/Press/Temp')).toMatch(/only reads/)
    expect(APP_INDUSTRIAL).toContain('opcua-pubsub')
    expect(INDUSTRIAL).toContain('opcua-pubsub')
    expect(sendsHeldValues({ type: 'opcua-pubsub' })).toBe(false)
  })

  it('listen to GOOSE on an interface or a capture, with points and never writes', () => {
    const points = [{ name: 'breaker', source: 'BAY1LD0/LLN0$GO$gcbTrip[1]q[2]' }]
    const { request } = bridgeSpec({ type: 'iec61850-goose', host: 'eth1', writes: true, intervalMs: 500, points, device: { simulation: true } })
    expect(request.source).toBe('iec61850-goose')
    expect(request.source_addr).toBe('eth1')
    // It is sent to: no poll interval, and writes stay off.
    expect(request.config).not.toHaveProperty('interval_ms')
    expect(request.config).toMatchObject({ writes: false, points, simulation: true })
    // A capture is played in place of the interface.
    expect(bridgeSpec({ type: 'iec61850-goose', host: 'eth1', device: { capture: 'station.pcap' } }).request.source_addr).toBe('')
    expect(() => bridgeSpec({ type: 'iec61850-goose' })).toThrow(/network interface/)
    expect(addressProblem({ type: 'iec61850-goose', writes: true, points }, '/goose/breaker')).toMatch(/never sent/)
    expect(APP_INDUSTRIAL).toContain('iec61850-goose')
    expect(INDUSTRIAL).toContain('iec61850-goose')
    expect(sendsHeldValues({ type: 'iec61850-goose' })).toBe(false)
  })

  it('are read always, and written only with writes on', () => {
    expect(directionOf(press)).toEqual({ input: true, output: false })
    expect(directionOf({ ...press, writes: true })).toEqual({ input: true, output: true })
    expect(sends(press)).toBe(true)
    expect(receives(press)).toBe(false)
    expect(receives({ ...press, writes: true })).toBe(true)
  })

  it('take values only at a point that may be written', () => {
    const on = { ...press, writes: true }
    expect(addressProblem(press, '/s7/press-1/setpoint')).toMatch(/turn its writes on/)
    expect(addressProblem(on, '/s7/press-1/setpoint')).toBeNull()
    expect(addressProblem(on, '/s7/press-1/cmd/run')).toBeNull()
    expect(addressProblem(on, '/s7/press-1/temp')).toMatch(/read only/)
    expect(addressProblem(on, '/s7/press-1/nothing')).toMatch(/not a point/)
    expect(addressProblem({ type: 'sparkplug', writes: true }, '/sparkplug/plant/line1/speed')).toBeNull()
    expect(addressProblem({ type: 'zigbee2mqtt', writes: true }, '/zigbee/kitchen/state')).toBeNull()
    expect(addressProblem({ type: 'zigbee2mqtt', name: 'House' }, '/zigbee/kitchen/state')).toMatch(/turn its writes on/)
  })

  it('are never given held values', () => {
    for (const type of INDUSTRIAL) expect(sendsHeldValues({ type })).toBe(false)
    expect(sendsHeldValues({ type: 'osc' })).toBe(true)
  })

  it('are the same protocols in the app and in electron', () => {
    expect([...APP_INDUSTRIAL]).toEqual(INDUSTRIAL)
  })
})
