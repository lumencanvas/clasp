import { describe, expect, it } from 'vitest'
import { asStudioCode, studioCode } from '../../src/lib/studio-code'

describe('Studio codes', () => {
  it('makes codes the bundled router accepts', () => {
    const a = studioCode()
    expect(a).toMatch(/^cpsk_[A-Za-z0-9]{24}$/)
    expect(studioCode()).not.toBe(a)
  })

  it('adds the prefix to a typed code once', () => {
    expect(asStudioCode('  my-long-code-here ')).toBe('cpsk_my-long-code-here')
    expect(asStudioCode('cpsk_abc')).toBe('cpsk_abc')
  })
})
