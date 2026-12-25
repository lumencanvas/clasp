import { describe, expect, it } from 'vitest'
import { PATCH_VERSION, parsePatchFile, toPatchFile } from '../../src/lib/patch-file'

const mqtt: any = {
  id: 'm1', type: 'mqtt', protocol: 'mqtt', name: 'Broker', host: 'localhost', port: 1883,
  password: 'pw', token: 't', authToken: 'a', tokenFileContent: 'f', status: 'connected', error: 'x', routerId: 'r1',
}
const cable: any = {
  id: 'c1', enabled: true, source: { protocol: 'mqtt', address: '/mqtt/broker/t' },
  target: { protocol: 'clasp', address: '/demo' }, transform: { type: 'direct' }, jacks: { in: ['m1', 'j1'], out: ['studio', 'j2'] },
}
const route: any = { ...cable, id: 'r1', jacks: undefined }

describe('patch file', () => {
  const file = toPatchFile({
    app: 'test',
    connections: [mqtt],
    extras: [{ id: 'studio', side: 'out' }],
    names: {},
    jacks: { m1: { in: [], out: [] } as any, studio: { in: [], out: [] } as any, gone: { in: [], out: [] } as any },
    routes: [cable, route],
  })

  it('leaves out secrets and live state', () => {
    const text = JSON.stringify(file)
    for (const k of ['password', 'token', 'authToken', 'tokenFileContent', 'status', 'routerId']) {
      expect(file.devices[0]).not.toHaveProperty(k)
    }
    expect(text).not.toContain('"pw"')
  })

  it('splits cables from older routes and drops jacks of devices it does not hold', () => {
    expect(file.cables.map((c) => c.id)).toEqual(['c1'])
    expect(file.routes.map((r) => r.id)).toEqual(['r1'])
    expect(Object.keys(file.jacks).sort()).toEqual(['m1', 'studio'])
  })

  it('reads back what it wrote', () => {
    const back = parsePatchFile(JSON.stringify(file))
    expect('error' in back).toBe(false)
    expect(back).toMatchObject({ patch: PATCH_VERSION, cables: [{ id: 'c1' }], devices: [{ id: 'm1' }] })
  })

  it('says plainly what is wrong with a file', () => {
    expect(parsePatchFile('{')).toEqual({ error: 'This file is not JSON.' })
    expect(parsePatchFile('{"a":1}')).toEqual({ error: 'This is not a CLASP Bridge patch file.' })
    expect((parsePatchFile(`{"patch":${PATCH_VERSION + 1}}`) as any).error).toMatch(/newer Bridge/)
  })

  it('drops malformed entries instead of failing the whole file', () => {
    const back: any = parsePatchFile(JSON.stringify({ patch: 1, devices: [{ id: 1 }, mqtt], cables: [{ id: 'x' }], extras: [{ id: 'e', side: 'up' }] }))
    expect(back.devices).toHaveLength(1)
    expect(back.cables).toHaveLength(0)
    expect(back.extras).toHaveLength(0)
  })
})

describe('device rails in patch files', () => {
  it('keeps the rails of devices in the file and drops the rest', () => {
    const file = toPatchFile({
      app: 'x', connections: [mqtt], extras: [], names: {}, jacks: {},
      sides: { m1: ['in'], gone: ['out'] }, routes: [],
    })
    expect(file.sides).toEqual({ m1: ['in'] })
    const back = parsePatchFile(JSON.stringify(file)) as any
    expect(back.sides).toEqual({ m1: ['in'] })
  })

  it('reads older files with no rails, and ignores bad entries', () => {
    const base = { patch: PATCH_VERSION, devices: [], extras: [], names: {}, jacks: {}, cables: [], routes: [] }
    expect((parsePatchFile(JSON.stringify(base)) as any).sides).toEqual({})
    expect((parsePatchFile(JSON.stringify({ ...base, sides: { a: ['in', 'up'], b: 'out' } })) as any).sides).toEqual({ a: ['in'] })
  })
})
