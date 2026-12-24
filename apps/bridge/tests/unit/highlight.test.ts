import { describe, it, expect } from 'vitest'
import { highlightSegments } from '../../src/lib/highlight'

describe('highlightSegments', () => {
  it('keeps markup in log text as text', () => {
    const line = '<img src=x onerror="alert(1)"> joined'
    const segs = highlightSegments(line, 'joined')
    expect(segs.map((s) => s.text).join('')).toBe(line)
    expect(segs).toEqual([
      { text: '<img src=x onerror="alert(1)"> ', mark: false },
      { text: 'joined', mark: true },
    ])
  })

  it('marks every match, case-insensitively and literally', () => {
    expect(highlightSegments('a.b A.B ab', 'a.b')).toEqual([
      { text: 'a.b', mark: true },
      { text: ' ', mark: false },
      { text: 'A.B', mark: true },
      { text: ' ab', mark: false },
    ])
  })

  it('returns the whole text unmarked without a query', () => {
    expect(highlightSegments('<b>x</b>')).toEqual([{ text: '<b>x</b>', mark: false }])
    expect(highlightSegments('')).toEqual([])
  })
})
