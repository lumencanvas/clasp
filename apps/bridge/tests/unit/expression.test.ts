import { describe, expect, it } from 'vitest'
import { compileExpression, evaluate, expressionProblem } from '../../src/lib/expression'

describe('expressions', () => {
  it('computes with value or x, operators, functions and constants', () => {
    expect(evaluate('value * 2 + 1', 3)).toBe(7)
    expect(evaluate('x ^ 2', 3)).toBe(9)
    expect(evaluate('2 ** 3 ** 2', 0)).toBe(512) // right associative
    expect(evaluate('-x ^ 2', 3)).toBe(-9)
    expect(evaluate('clamp(value, 0, 1)', 4)).toBe(1)
    expect(evaluate('lerp(10, 20, value)', 0.5)).toBe(15)
    expect(evaluate('value > 0.5 ? 1 : 0', 0.7)).toBe(1)
    expect(evaluate('!(value > 0.5) && 1', 0.2)).toBe(1)
    expect(evaluate('sin(PI / 2)', 0)).toBeCloseTo(1)
    expect(evaluate('max(1, value, 3)', 5)).toBe(5)
    expect(evaluate('7 % 4', 0)).toBe(3)
  })

  it('refuses anything that is not arithmetic', () => {
    for (const text of ['process.exit()', 'window', 'constructor', 'value.constructor', '"a"', 'x = 1', 'alert(1)', '[1]', 'value;1', 'toString(1)', 'hasOwnProperty(1)', '__proto__', 'valueOf()']) {
      expect(expressionProblem(text), text).not.toBeNull()
    }
    expect(() => compileExpression('pow(1)')).toThrow()
    expect(() => evaluate('nope(1)', 1)).toThrow()
  })

  it('says nothing about a good one', () => {
    expect(expressionProblem('round(value * 127)')).toBeNull()
  })
})
