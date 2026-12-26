/**
 * Signals through the app end to end: UDP in, the router, a signal route,
 * UDP out. Runs when clasp-service and clasp-router are built
 * (`cargo build -p clasp-service -p clasp-router-server -p clasp-cli`).
 */
import { createRequire } from 'node:module'
import { afterAll, beforeAll, describe, expect, it } from 'vitest'
import {
  artDmx, binaries, oscAddress, oscBundle, oscFloat, settle, startApp, udp, until,
} from './harness'

const require = createRequire(import.meta.url)
const ROUTER = 7600
const OSC_IN = 7601
const ARTNET_IN = 7602
const OSC_BOTH = 7603

const osc = { type: 'osc', protocol: 'osc', bind: '127.0.0.1' }

describe.skipIf(!binaries)('the signal path', () => {
  let app: Awaited<ReturnType<typeof startApp>>
  let client: any
  let node: Awaited<ReturnType<typeof udp>>
  let device: Awaited<ReturnType<typeof udp>>
  const nodePort = 7610
  const devicePort = 7611

  beforeAll(async () => {
    app = await startApp()
    node = await udp(nodePort)
    device = await udp(devicePort)
    await app.routers.add({ id: 'router', name: 'Router', address: `127.0.0.1:${ROUTER}` })
    const { Clasp } = require('@clasp-to/core')
    client = new Clasp(`ws://127.0.0.1:${ROUTER}`)
    await client.connect()
    // Set before the OSC connection exists: its snapshot brings it.
    client.set('/both/early', 1)
    await app.connect({ ...osc, id: 'osc-in', name: 'OSC in', port: OSC_IN })
    await app.connect({
      id: 'artnet', type: 'artnet', protocol: 'artnet', name: 'Art-Net',
      host: '127.0.0.1', port: ARTNET_IN, outputAddress: `127.0.0.1:${nodePort}`,
    })
    await app.connect({
      ...osc, id: 'osc-both', name: 'OSC both', port: OSC_BOTH, namespace: '/both',
      outputAddress: `127.0.0.1:${devicePort}`,
    })
  }, 20000)

  afterAll(async () => {
    client?.close()
    await app?.stop()
    node?.close()
    device?.close()
  }, 10000)

  const went = (address: string) => device.packets.filter((p) => oscAddress(p) === address).length

  it('carries an OSC fader through a route to an Art-Net channel', async () => {
    for (const n of [1, 2]) {
      app.routes.add({
        id: `fader${n}`, enabled: true,
        source: { protocol: 'osc', address: `/osc/1/fader${n}` },
        target: { protocol: 'artnet', dmxUniverse: 0, dmxChannel: n },
        transform: { type: 'scale', scaleInMin: 0, scaleInMax: 1, scaleOutMin: 0, scaleOutMax: 255 },
      })
    }
    device.send(oscFloat('/1/fader1', 0.5), OSC_IN)
    await until(() => node.packets.length > 0, 'an Art-Net packet')
    await settle()
    expect(node.packets).toHaveLength(1) // one fader move, one frame
    expect(artDmx(node.packets[0])).toMatchObject({ universe: 0 })
    expect(artDmx(node.packets[0])!.levels[0]).toBe(128)
    expect(client.cached('/artnet/0/1') ?? 128).toBe(128)
  })

  it('reads every message of an OSC bundle', async () => {
    node.packets.length = 0
    device.send(oscBundle(oscFloat('/1/fader1', 1), oscFloat('/1/fader2', 1)), OSC_IN)
    await until(() => node.packets.length >= 2, 'both channels')
    expect([...artDmx(node.packets[1])!.levels.subarray(0, 2)]).toEqual([255, 255])
  })

  it('sends out what others set under the namespace, old values and bundles too', async () => {
    await until(() => went('/early'), 'the value set before it connected')
    expect(went('/early')).toBe(1)
    client.set('/both/lamp', 0.25)
    client.bundle([{ set: ['/both/a', 1] }, { set: ['/both/b', 2] }])
    client.emit('/both/go', 3)
    client.set('/elsewhere', 1)
    await until(() => went('/lamp') && went('/a') && went('/b') && went('/go'), 'the OSC packets')
    expect(went('/elsewhere')).toBe(0)
  })

  it('does not send its own input back out, but does send a later write of it', async () => {
    device.send(oscFloat('/knob', 0.75), OSC_BOTH)
    const seen = (x: any) => x.address === '/both/knob' && x.protocol === 'clasp'
    await until(() => app.sent.some((s) => s.channel === 'signals' && s.data.signals.some(seen)), 'the router to have it')
    await settle()
    expect(went('/knob')).toBe(0)
    client.set('/both/knob', 0.75)
    await until(() => went('/knob'), 'the later write')
  })

  it('reports test signals as the bridge answers them', async () => {
    const test = (s: any) => app.call('send-test-signal', s)
    expect(await test({ bridgeId: 'osc-both', protocol: 'osc', signalAddress: '/test', value: 0.5 }))
      .toEqual({ success: true, address: '/both/test' })
    await until(() => went('/test'), 'the test packet')
    expect((await test({ bridgeId: 'osc-in', protocol: 'osc', signalAddress: '/test', value: 1 })).error)
      .toMatch(/only receives/)
    expect((await test({ bridgeId: 'artnet', protocol: 'artnet', signalAddress: '/test', value: 1 })).success).toBe(false)
    expect((await test({ protocol: 'mqtt', signalAddress: '/test', value: 1 })).error).toMatch(/No running mqtt/)
    const batch = await app.call('send-test-signal-batch', {
      signals: [{ bridgeId: 'osc-both', signalAddress: '/t2', value: 1 }, { bridgeId: 'gone', signalAddress: '/x', value: 1 }],
    })
    expect(batch).toMatchObject({ success: false, sent: 1 })
  })

  it('restarts a connection that is saved with an output address', async () => {
    await app.call('start-server', {
      ...osc, id: 'osc-in', name: 'OSC in', routerId: 'router', port: OSC_IN, outputAddress: `127.0.0.1:${devicePort}`,
    })
    await until(() => app.state.bridgeRouterConnections.get('osc-in')?.welcomed, 'the router')
    client.set('/osc/after-edit', 1)
    await until(() => went('/after-edit'), 'output from the edited connection')
  })

  it('says why a route cannot send', async () => {
    const result = await app.call('route-signal', {
      sourceId: 'osc-in', protocol: 'midi', address: '/midi/default/ch/0/cc/1', value: 1,
    })
    expect(result).toEqual({ success: false, error: expect.stringMatching(/No running midi/) })
  })
})
