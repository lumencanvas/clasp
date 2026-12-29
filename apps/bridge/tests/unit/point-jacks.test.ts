import { describe, expect, it } from 'vitest'
import { planPointJacks, pointJacks } from '../../src/lib/industrial'
import type { Connection } from '../../src/lib/types'

const press: Partial<Connection> = {
  protocol: 's7',
  namespace: '/s7/press',
  points: [
    { name: 'temp', source: 'DB1.DBD0', type: 'float32', unit: 'C', range: [0, 300] },
    { name: 'setpoint', source: 'DB1.DBD4', access: 'readwrite', range: [0, 250] },
    { name: 'run', address: 'cmd/run', source: 'M0.0', type: 'bool', access: 'write' },
    { name: 'count', source: 'DB1.DBD8' },
  ],
}

describe('pointJacks', () => {
  it('makes each readable point an input and each writable one an output, at its address', () => {
    const { inputs, outputs } = pointJacks(press)
    expect(inputs.map((j) => [j.name, j.endpoint.address, j.min, j.max, j.unit])).toEqual([
      ['temp', '/s7/press/temp', 0, 300, 'C'],
      ['setpoint', '/s7/press/setpoint', 0, 250, ''],
      ['count', '/s7/press/count', 0, 100, ''],
    ])
    expect(outputs.map((j) => [j.name, j.endpoint.address, j.min, j.max])).toEqual([
      ['setpoint', '/s7/press/setpoint', 0, 250],
      ['run', '/s7/press/cmd/run', 0, 1],
    ])
    expect(new Set([...inputs, ...outputs].map((j) => j.endpoint.protocol))).toEqual(new Set(['s7']))
    expect(new Set([...inputs, ...outputs].map((j) => j.type))).toEqual(new Set(['value']))
  })
})

describe('planPointJacks', () => {
  const jack = (id: string, address: string, name = id) => ({
    id, name, type: 'value' as const, min: 0, max: 100, unit: '', endpoint: { protocol: 's7' as const, address },
  })

  it('gives a new device a jack for every point', () => {
    const plan = planPointJacks({ inputs: [], outputs: [] }, undefined, press)
    expect(plan.add.filter((a) => a.side === 'in')).toHaveLength(3)
    expect(plan.add.filter((a) => a.side === 'out')).toHaveLength(2)
    expect(plan.update).toEqual([])
    expect(plan.remove).toEqual([])
  })

  it('drops the jack of a point removed, follows a point changed, and keeps jacks added by hand', () => {
    const have = {
      inputs: [jack('a', '/s7/press/temp'), jack('b', '/s7/press/count'), jack('h', '/s7/press/_status', 'status')],
      outputs: [],
    }
    const after = {
      ...press,
      points: [
        { name: 'oven', address: 'temp', source: 'DB1.DBD0', range: [0, 400] as [number, number] },
        { name: 'speed', source: 'DB1.DBD12' },
      ],
    }
    const plan = planPointJacks(have, press, after)
    expect(plan.remove).toEqual([{ side: 'in', id: 'b' }])
    expect(plan.update).toEqual([{ side: 'in', id: 'a', change: { name: 'oven', min: 0, max: 400, unit: '' } }])
    expect(plan.add.map((a) => a.jack.endpoint.address)).toEqual(['/s7/press/speed'])
  })

  it('leaves a jack the user renamed when its point did not change', () => {
    const have = { inputs: [jack('a', '/s7/press/temp', 'Oven temperature')], outputs: [] }
    const one = { ...press, points: [press.points![0]] }
    expect(planPointJacks(have, one, one)).toEqual({ add: [], update: [], remove: [] })
  })
})

describe('qualityKey', () => {
  it("names a point as the gateway's _quality does", async () => {
    const { qualityKey } = await import('../../src/lib/industrial')
    const plc = { protocol: 's7', points: [{ name: 'temp', source: 'DB1.DBD0', address: 'line/temp' }] } as any
    expect(qualityKey(plc, '/s7/press', '/s7/press/line/temp')).toBe('temp')
    expect(qualityKey(plc, '/s7/press', '/s7/press/other')).toBeUndefined()
    // A gateway that learns its points knows them by address.
    const house = { protocol: 'zigbee2mqtt' } as any
    expect(qualityKey(house, '/zigbee/house', '/zigbee/house/hall/sensor/temperature')).toBe('hall/sensor/temperature')
    expect(qualityKey(house, '/zigbee/house', '/zigbee/houseboat/x')).toBeUndefined()
    expect(qualityKey({ protocol: 'sparkplug' } as any, '/sparkplug', '/sparkplug/Plant/Line1/Temp')).toBe('Plant/Line1/Temp')
  })
})

describe('gatewaySays', () => {
  it("says what a gateway's status means for its card", async () => {
    const { gatewaySays } = await import('../../src/lib/industrial')
    expect(gatewaySays(undefined, 's7')).toBeNull()
    expect(gatewaySays({ state: 'connecting' }, 's7')).toMatchObject({ cls: 'busy', text: 'Connecting to the PLC' })
    expect(gatewaySays({ state: 'down', error: 'connection refused' }, 'logix')).toMatchObject({
      cls: 'bad', problem: { title: 'The controller does not answer', hint: 'connection refused' },
    })
    expect(gatewaySays({ state: 'up', points: 12, bad: 0 }, 'opcua')).toEqual({ cls: 'live', text: 'Reading 12 points', note: undefined })
    expect(gatewaySays({ state: 'up', points: 12, bad: 2 }, 'modbus')).toMatchObject({ cls: 'warn', text: '2 of 12 points not read' })
    expect(gatewaySays({ state: 'up', points: 12, bad: 2, doubtful: ['spare'] }, 'bacnet')?.note)
      .toBe('2 of 12 points are not read. 1 value is in doubt. Hover one for why.')
    expect(gatewaySays({ state: 'up', points: 12, bad: 0, doubtful: ['a', 'b'] }, 'opcua')).toEqual({
      cls: 'live', text: 'Reading 12 points', note: '2 values are in doubt. Hover one for why.',
    })
    expect(gatewaySays({ state: 'up', points: 3, bad: 0, last_write: { point: 'setpoint', ok: false, why: 'over 250' } }, 's7')?.note)
      .toBe('A write to setpoint was refused: over 250')
  })

  it('counts devices for a gateway on a radio network', async () => {
    const { gatewaySays } = await import('../../src/lib/industrial')
    expect(gatewaySays({ state: 'up', points: 0, devices: 0, offline: 0 }, 'zigbee2mqtt')).toMatchObject({ cls: 'busy', text: 'Waiting for its devices' })
    expect(gatewaySays({ state: 'up', points: 40, bad: 0, devices: 9, offline: 0 }, 'zigbee2mqtt')).toEqual({ cls: 'live', text: '9 devices', note: undefined })
    // A device offline makes its points bad: the card counts the device.
    expect(gatewaySays({ state: 'up', points: 40, bad: 6, devices: 9, offline: 2 }, 'zwave-js-ui')).toEqual({
      cls: 'warn', text: '2 of 9 devices offline', note: '2 devices are offline or not heard from: their points are not read.',
    })
    expect(gatewaySays({ state: 'up', points: 4, devices: 1, offline: 0, doubtful: ['field/temp'] }, 'ttn')?.note)
      .toBe('1 value is in doubt. Hover one for why.')
    expect(gatewaySays({ state: 'up', devices: 3, offline: 0, last_write: { point: 'kitchen/state', ok: false, why: 'the device is offline' } }, 'zigbee2mqtt')?.note)
      .toBe('A write to kitchen/state was refused: the device is offline')
    expect(gatewaySays({ state: 'down', error: 'Zigbee2MQTT says it is offline' }, 'zigbee2mqtt')).toMatchObject({
      cls: 'bad', problem: { title: 'Zigbee2MQTT says it is offline' },
    })
    expect(gatewaySays({ state: 'down', error: 'connection refused' }, 'chirpstack')).toMatchObject({
      problem: { title: 'The broker does not answer', hint: 'connection refused' },
    })
  })
})
