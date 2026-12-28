import { describe, expect, it } from 'vitest'
import { addressingFrom, mergeSclPoints, sclSaid } from '../../src/lib/scl'

describe('mergeSclPoints', () => {
  it("keeps a point's own settings and the points the file lacks", () => {
    const current = [
      { name: 'breaker', source: 'BAY1LD0/XCBR1.Pos.stVal[ST]', description: 'Feeder 3 breaker' },
      { name: 'pickup', source: 'BAY1LD0/PTOC1.StrVal.setMag.f[SP]', access: 'readwrite' },
    ]
    const fresh = [
      { name: 'xcbr1_pos_stval', address: 'xcbr1/pos/stval', source: 'BAY1LD0/XCBR1.Pos.stVal[ST]' },
      { name: 'cswi1_pos_operate', address: 'cswi1/pos/operate', source: 'BAY1LD0/CSWI1.Pos[CO]', access: 'write' },
    ]
    expect(mergeSclPoints(current, fresh)).toEqual([
      { name: 'breaker', address: 'xcbr1/pos/stval', source: 'BAY1LD0/XCBR1.Pos.stVal[ST]', description: 'Feeder 3 breaker' },
      fresh[1],
      current[1],
    ])
    expect(sclSaid('bay.icd', fresh)).toBe('bay.icd: 1 point read, 1 control.')
  })
})

describe('addressingFrom', () => {
  it("fills the IED's addressing only where the device gives none", () => {
    expect(addressingFrom({ psel: '00000002', tsel: '', reports: ['A/LLN0$BR$b'] }, { psel: '00000001', tsel: '0001', ap_title: '1.3.9999.33' })).toEqual({
      psel: '00000002',
      tsel: '0001',
      ap_title: '1.3.9999.33',
      reports: ['A/LLN0$BR$b'],
    })
    expect(addressingFrom({ a: 1 }, undefined)).toEqual({ a: 1 })
  })
})
