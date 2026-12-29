import { describe, it, expect } from 'vitest'
import { dbcPoints, isDbc, j1939DbcPoints, mergeDbcPoints } from '../../src/lib/dbc'

const DBC = `VERSION ""

BO_ 256 EngineData: 8 ECU
 SG_ EngineSpeed : 0|16@1+ (0.25,0) [0|16383.75] "rpm" Gateway
 SG_ Gear : 28|4@1+ (1,0) [0|15] "" Gateway

BO_ 2566844926 Dash: 8 Gateway
 SG_ Mode M : 0|8@1+ (1,0) [0|0] "" ECU
 SG_ Fuel m1 : 8|8@1+ (0.5,0) [0|100] "%" ECU

BO_ 3221225472 VECTOR__INDEPENDENT_SIG_MSG: 0 Vector__XXX
 SG_ Loose : 0|8@1+ (1,0) [0|0] "" Vector__XXX
`

describe('DBC files as CAN points', () => {
  it('make every signal a point, as the gateway would', () => {
    expect(isDbc(DBC)).toBe(true)
    expect(isDbc('name,source\nrpm,40001')).toBe(false)
    const points = dbcPoints(DBC)
    expect(points.map((p) => p.source)).toEqual(['EngineData.EngineSpeed', 'EngineData.Gear', 'Dash.Mode', 'Dash.Fuel'])
    expect(points[0]).toEqual({ name: 'enginedata_enginespeed', address: 'enginedata/enginespeed', source: 'EngineData.EngineSpeed', unit: 'rpm', range: [0, 16383.75] })
    // A range of 0 to 0 is none.
    expect(points[2].range).toBeUndefined()
    expect(points[3]).toMatchObject({ address: 'dash/fuel', unit: '%', range: [0, 100] })
  })

  it('keep what was set on points already there', () => {
    const fresh = dbcPoints(DBC)
    const merged = mergeDbcPoints([{ name: 'gear', source: 'EngineData.Gear', access: 'readwrite' }], fresh)
    expect(merged[1]).toMatchObject({ name: 'gear', access: 'readwrite' })
    expect(merged).toHaveLength(4)
    expect(() => dbcPoints('VERSION ""')).toThrow(/no signals/)
  })

  it('on a J1939 bus, keep the messages the gateway reads itself, and DM1', () => {
    const fresh = j1939DbcPoints(DBC, [])
    expect(fresh.map((p) => p.source)).toEqual(['EngineData.EngineSpeed', 'EngineData.Gear', 'Dash.Mode', 'Dash.Fuel', 'DM1'])
    const kept = j1939DbcPoints(DBC, [{ name: 'engine_faults', source: 'DM1 from 0' }, { name: 'vin', source: 'VIN' }, { name: 'old', source: 'Gone.Signal' }])
    expect(kept.map((p) => p.source)).toEqual(['EngineData.EngineSpeed', 'EngineData.Gear', 'Dash.Mode', 'Dash.Fuel', 'DM1 from 0', 'VIN'])
  })
})
