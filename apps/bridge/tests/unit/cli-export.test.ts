import { readdirSync, readFileSync } from 'node:fs'
import { createRequire } from 'node:module'
import path from 'node:path'
import { describe, expect, it } from 'vitest'

const require = createRequire(import.meta.url)
const { exportCommands } = require('../../electron/ipc/cli-export.js')
const { relayArgs } = require('../../electron/ipc/relay-args.js')

const remote = { id: 'far', name: 'Far', isRemote: true, address: 'wss://relay.example.org', token: 'SECRET' }

describe('exportCommands', () => {
  it('prints -b, -a, --output, -o and -r, and keeps secrets out', () => {
    const { cli, docker } = exportCommands({
      routers: [
        remote,
        { id: 'l', name: 'Local', address: 'localhost:7330', token: 'SECRET' },
        { id: 'f', name: 'Fed', address: '0.0.0.0:7331', federationEnabled: true, federationHub: 'wss://u:SECRET@hub', federationToken: 'SECRET' },
        { id: 't', name: 'File', address: '0.0.0.0:7332', authEnabled: true, tokenFileContent: 'SECRET' },
      ],
      connections: [
        { type: 'osc', name: 'OSC', port: 9000, outputAddress: '10.0.0.2:8000', routerId: 'far' },
        { type: 'mqtt', name: 'M', host: 'h', topics: ['a/#'], authEnabled: true, username: 'me', password: 'SECRET', routerId: 'l' },
        { type: 'websocket', name: 'W', mode: 'client', host: 'wss://u:SECRET@x/y?token=SECRET', routerId: 't' },
        { type: 'http', name: 'H', authToken: 'SECRET', routerId: 'l' },
        { type: 'socketio', name: 'S', token: 'SECRET', routerId: 'l' },
        { type: 'osc', name: 'Lost\nrm -rf x', routerId: 'gone' },
      ],
    })
    expect(cli + docker).not.toContain('SECRET')
    expect(cli).toContain(
      'clasp bridge -b osc -a 0.0.0.0:9000 --output 10.0.0.2:8000 -r wss://relay.example.org --token YOUR_TOKEN'
    )
    expect(cli).toContain("-o 'topics=[\"a/#\"]'")
    expect(cli).toContain('-o password=YOUR_PASSWORD -r ws://localhost:7330 --token YOUR_TOKEN')
    // The Studio as the Bridge runs it, its code in a file of its own.
    expect(cli).toMatch(/^clasp-relay --host 127\.0\.0\.1 --ws-port 7330 .*--admin-token studio\/code /m)
    expect(cli).toContain("# studio/code: the Studio's code on one line")
    // A connection without its router is named, not given another; its name
    // cannot leave the comment.
    expect(cli).toContain('# Lost rm -rf x\n# Not exported')
  })

  it('runs the Studio with only flags clasp-relay has', () => {
    const { args } = relayArgs({
      address: '0.0.0.0:7330', name: 'R', announce: true, rateLimit: 5, maxSessions: 5, sessionTimeout: 9,
      paramTtl: 1, signalTtl: 1, token: 'cpsk_x', tokenTtl: 1, corsOrigin: 'c',
      useAppConfig: true, appConfigContent: '{}', useRules: true, rulesContent: '{}',
      mqttBridgeEnabled: true, mqttBridgeNamespace: '/m', oscBridgeEnabled: true, oscBridgeNamespace: '/o',
      quicEnabled: true, certPath: 'c', keyPath: 'k', persistEnabled: true, persistInterval: 1,
      journalEnabled: true, journalBackend: 'defra', defraUrl: 'http://d',
      federationEnabled: true, federationHub: 'h', federationId: 'i', federationToken: 't',
      consoleEnabled: true, healthEnabled: true, metricsEnabled: true, drainTimeout: 1,
    }, '/s')
    const more = relayArgs({ address: 'localhost:1', noTtl: true, journalEnabled: true, journalMemory: true }, '/s').args
    const dir = path.resolve(__dirname, '../../../../deploy/relay/src')
    const source = [path.join(dir, 'config.rs'), ...readdirSync(path.join(dir, 'config')).filter((f) => f.endsWith('.rs')).map((f) => path.join(dir, 'config', f))]
      .map((f) => readFileSync(f, 'utf8')).join('\n')
    const flags = [...new Set([...args, ...more, '--health-host', '--metrics-host'].filter((a: string) => a.startsWith('--')))]
    expect(flags.length).toBeGreaterThan(40)
    // A flag is a field of its name, or one given its name with long = "...".
    const known = (f: string) => new RegExp(`pub ${f.slice(2).replace(/-/g, '_')}:`).test(source) || source.includes(`long = "${f.slice(2)}"`)
    expect(flags.filter((f) => !known(f))).toEqual([])
  })

  it('prints a PLC with its points and options, and its password left out', () => {
    const { cli } = exportCommands({
      routers: [{ id: 'l', name: 'Local', address: 'localhost:7330' }],
      connections: [{
        type: 'opcua', name: 'Plant', host: 'opc.tcp://10.0.0.7:4840', namespace: '/opcua/plant', routerId: 'l',
        device: { username: 'op', password: 'SECRET' }, writes: true,
        points: [{ name: 'temp', source: 'ns=2;s=Temp' }],
      }],
    })
    expect(cli).not.toContain('SECRET')
    expect(cli).toContain(
      "clasp bridge -b opcua -a opc.tcp://10.0.0.7:4840 -o username=op -o password=YOUR_PASSWORD " +
      `-o 'points=[{"name":"temp","source":"ns=2;s=Temp"}]' -o writes=true -o namespace=/opcua/plant -r ws://localhost:7330`
    )
  })
})
