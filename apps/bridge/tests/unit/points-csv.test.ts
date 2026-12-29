import { describe, expect, it } from 'vitest'
import { accessOf, pointsFromCsv, pointsToCsv } from '../../src/lib/points'
import { gatewaySays, pointPath } from '../../src/lib/industrial'

describe('points from CSV', () => {
  it('reads Excel and Mac line endings, a sep= line and comments above the header', () => {
    const mac = 'name,source\rtemp,%IW0\rrun,%Q0.0'
    expect(pointsFromCsv(mac).map((p) => p.name)).toEqual(['temp', 'run'])
    const excel = 'sep=;\r\nname;source;access\r\ntemp;DB1.DBD0;RW\r\n'
    expect(pointsFromCsv(excel)).toEqual([{ name: 'temp', source: 'DB1.DBD0', access: 'readwrite' }])
    const commented = '# exported from the line 3 HMI\nname,source\ntemp,AV1'
    expect(pointsFromCsv(commented)).toEqual([{ name: 'temp', source: 'AV1' }])
  })

  it('says the line a bad row is on, blank lines counted', () => {
    expect(() => pointsFromCsv('name,source,min\n\ntemp,AV1,x')).toThrow('row 3: min "x" is not a number')
  })

  it('saves a raw to engineering map as the gain and offset it is', () => {
    const csv = pointsToCsv([{ name: 'level', source: '%IW0', scale: { raw: [0, 27648], eng: [0, 100] } }])
    const [back] = pointsFromCsv(csv)
    expect(back.scale).toMatchObject({ offset: 0 })
    expect((back.scale as { gain: number }).gain).toBeCloseTo(100 / 27648, 12)
  })
})

describe('a point', () => {
  it('takes access as the gateway reads it', () => {
    expect(['rw', 'RW', 'read-write', 'readwrite'].map(accessOf)).toEqual(['readwrite', 'readwrite', 'readwrite', 'readwrite'])
    expect(['w', 'wo', 'write'].map(accessOf)).toEqual(['write', 'write', 'write'])
    expect(['', 'ro', 'r', undefined].map(accessOf)).toEqual(['', '', '', ''])
    expect(accessOf('sometimes')).toBe('sometimes')
  })

  it('is at its address trimmed at both ends', () => {
    expect(pointPath({ name: 'temp', source: 'x', address: 'line1/temp/' })).toBe('/line1/temp')
  })
})

describe('the card', () => {
  it('counts one point as one', () => {
    expect(gatewaySays({ state: 'up', points: 1, bad: 0 }, 's7')?.text).toBe('Reading 1 point')
    expect(gatewaySays({ state: 'up', points: 5, bad: 1 }, 's7')?.note).toBe('1 of 5 points is not read. Hover one for why.')
    expect(gatewaySays({ state: 'up', bad: 1 }, 's7')?.text).toBe('1 point not read')
  })
})

describe('a gateway', () => {
  it('on a serial line is a Modbus device still', async () => {
    const { categoryOf } = await import('../../src/lib/catalog')
    expect(categoryOf({ protocol: 'modbus-rtu', type: 'modbus-rtu' }, 'in')?.id).toBe('industrial-in')
  })

  it('says only names are in doubt', async () => {
    const { readStatus } = await import('../../src/lib/industrial')
    expect(readStatus({ state: 'up', doubtful: ['spare', 3, null] })?.doubtful).toEqual(['spare'])
    expect(readStatus({ state: 'up', doubtful: 'spare' })?.doubtful).toEqual([])
    expect(readStatus({ state: 'up' })?.doubtful).toBeUndefined()
  })
})
