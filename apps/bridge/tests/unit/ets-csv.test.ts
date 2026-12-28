import { describe, it, expect } from 'vitest'
import { pointsFromCsv } from '../../src/lib/points'

describe('an ETS group address export', () => {
  it('reads the 1/1 layout, one row per group address', () => {
    const csv = [
      '"Group name";"Address";"Central";"Unfiltered";"Description";"DatapointType";"Security"',
      '"Kitchen light";"1/1/1";"";"";"Ceiling";"DPST-1-1";"Auto"',
      '"Kitchen light";"1/1/2";"";"";"";"DPST-1-11";"Auto"',
      '"Spare";"4/0/0";"";"";"";"";"Auto"',
    ].join('\n')
    expect(pointsFromCsv(csv)).toEqual([
      { name: 'kitchen_light', source: '1/1/1 DPST-1-1', description: 'Ceiling' },
      { name: 'kitchen_light_2', source: '1/1/2 DPST-1-11' },
      { name: 'spare', source: '4/0/0' },
    ])
  })

  it('reads the 3/1 layout, its main and middle groups as folders', () => {
    const csv = [
      'Main\tMiddle\tSub\tAddress\tCentral\tUnfiltered\tDescription\tDatapointType\tSecurity',
      'Lighting\t\t\t1/-/-\t\t\t\t\tAuto',
      '\tGround floor\t\t1/1/-\t\t\t\t\tAuto',
      '\t\tKitchen\t1/1/1\t\t\t\tDPST-1-1\tAuto',
    ].join('\n')
    expect(pointsFromCsv(csv)).toEqual([
      { name: 'kitchen', source: '1/1/1 DPST-1-1', address: 'lighting/ground_floor/kitchen' },
    ])
  })

  it('leaves a plain point list alone', () => {
    expect(pointsFromCsv('name,source\ntemp,1/0/1 9.001')).toEqual([{ name: 'temp', source: '1/0/1 9.001' }])
  })
})
