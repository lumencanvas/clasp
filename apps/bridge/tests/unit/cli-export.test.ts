import { readFileSync } from 'node:fs'
import { createRequire } from 'node:module'
import path from 'node:path'
import { describe, expect, it } from 'vitest'

const require = createRequire(import.meta.url)
const { exportCommands, relayArgs } = require('../../electron/ipc/cli-export.js')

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
    expect(cli).toMatch(/^clasp-router --listen 127\.0\.0\.1:7330 .*--token YOUR_TOKEN$/m)
    // A connection without its router is named, not given another; its name
    // cannot leave the comment.
    expect(cli).toContain('# Lost rm -rf x\n# Not exported')
  })

  it('gives clasp-relay only flags it has', () => {
    const args: string[] = relayArgs({
      address: '0.0.0.0:7330', name: 'R', maxSessions: 5, sessionTimeout: 9,
      authEnabled: true, authPort: 1, authDb: 'a', adminTokenPath: 'b', tokenTtl: 1, corsOrigin: 'c',
      quicEnabled: true, quicPort: 2, certPath: 'c', keyPath: 'k',
      mqttBridgeEnabled: true, mqttBridgePort: 3, mqttBridgeNamespace: '/m',
      oscBridgeEnabled: true, oscBridgePort: 4, oscBridgeNamespace: '/o',
      paramTtl: 1, signalTtl: 1, persistEnabled: true, persistPath: 'p', persistInterval: 1,
      journalEnabled: true, journalPath: 'j', federationEnabled: true, federationHub: 'h',
      federationId: 'i', federationToken: 't', healthEnabled: true, healthPort: 5,
      metricsEnabled: true, metricsPort: 6, drainTimeout: 1, rendezvousPort: 7, rendezvousTtl: 1, rulesPath: 'r',
    }).concat(relayArgs({ noTtl: true, journalEnabled: true, journalMemory: true }), '--health-host', '--metrics-host')
    const source = ['config.rs', 'config/listener_args.rs'].map((f) =>
      readFileSync(path.resolve(__dirname, '../../../../deploy/relay/src', f), 'utf8')).join('\n')
    const flags = [...new Set(args.filter((a) => a.startsWith('--')))]
    expect(flags.length).toBeGreaterThan(30)
    const unknown = flags.filter((f) => !new RegExp(`pub ${f.slice(2).replace(/-/g, '_')}:`).test(source))
    expect(unknown).toEqual([])
  })
})
