// The code a cable amounts to, with @clasp-to/core: what Under the hood
// shows in Pro, so anyone can take a patch into their own app.

import type { Shape } from './shape'
import type { SigType } from './signal-types'

const FEEL_CODE: Record<string, string> = {
  linear: 't',
  easein: 't * t',
  easeout: '1 - (1 - t) * (1 - t)',
  scurve: 't * t * (3 - 2 * t)',
  snapup: 't ** 4',
  easedown: 'Math.sqrt(t)',
}

function n(x: number): string {
  return Number.isInteger(x) ? String(x) : String(+x.toFixed(4))
}

export function cableSnippet(opts: {
  url: string
  from: string
  to: string
  type: SigType
  shape: Shape
}): string {
  const { url, from, to, type, shape: s } = opts
  const lines: string[] = []
  lines.push(`import { ClaspBuilder } from '@clasp-to/core'`)
  lines.push('')
  lines.push(`const clasp = await new ClaspBuilder('${url}').withName('My app').connect()`)
  lines.push('')
  lines.push('function shape(v) {')
  lines.push(`  let t = Math.min(1, Math.max(0, (v - ${n(s.inMin)}) / ${n(s.inMax - s.inMin || 1)}))`)
  if (s.flip) lines.push('  t = 1 - t')
  if (s.feel !== 'linear') lines.push(`  t = ${FEEL_CODE[s.feel]}`)
  if (s.asSwitch) lines.push(`  t = t >= ${n(s.threshold)} ? 1 : 0`)
  lines.push(`  let out = ${n(s.outMin)} + t * ${n(s.outMax - s.outMin)}`)
  if (s.expression) lines.push(`  // then the Bridge expression: ${s.expression.replace(/\n/g, ' ')}`)
  if (s.limit) lines.push(`  out = Math.min(${n(Math.max(s.floor, s.ceiling))}, Math.max(${n(Math.min(s.floor, s.ceiling))}, out))`)
  lines.push('  return out')
  lines.push('}')
  lines.push('')
  const send = type === 'hit' ? 'emit' : type === 'flow' ? 'stream' : 'set'
  const opt = s.maxRate ? `, { maxRate: ${n(s.maxRate)} }` : ''
  lines.push(`clasp.on('${from}', (v) => {`)
  if (s.smooth > 0) lines.push(`  // The Bridge also smooths this cable (${Math.round(s.smooth * 100)}%).`)
  lines.push(`  clasp.${send}('${to}', shape(typeof v === 'number' ? v : v?.velocity ?? 0))`)
  lines.push(`}${opt})`)
  return lines.join('\n')
}
