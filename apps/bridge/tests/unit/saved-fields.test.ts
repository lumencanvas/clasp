// Every setting a patch file may give a device is one the app keeps when
// it saves its connections: otherwise it works until the next start.
import { readFileSync } from 'node:fs'
import path from 'node:path'
import { describe, expect, it } from 'vitest'

const root = path.resolve(__dirname, '../..')
const read = (f: string) => readFileSync(path.join(root, f), 'utf8')

describe('saveConnections', () => {
  it('keeps every field a device from a file can have', () => {
    const saved = read('src/composables/useConnections.ts').match(/function saveConnections[\s\S]*?\n}\n/)![0]
    const industrial = read('src/lib/industrial-check.ts').match(/export function readIndustrial[\s\S]*?\n}\n/)![0]
    const check = read('src/lib/patch-check.ts') + industrial
    const lists = [...check.matchAll(/const (?:TEXT|NUMBERS|FLAGS) = \[([^\]]*)\]/g)].flatMap((m) => [...m[1].matchAll(/'(\w+)'/g)].map((x) => x[1]))
    const direct = [...check.matchAll(/\bout\.(\w+) =/g)].map((m) => m[1])
    const fields = [...new Set([...lists, ...direct])]
    expect(fields).toEqual(expect.arrayContaining(['points', 'writes', 'device', 'intervalMs', 'topics']))
    expect(fields.filter((f) => !new RegExp(`\\bs\\.${f}\\b`).test(saved))).toEqual([])
  })
})
