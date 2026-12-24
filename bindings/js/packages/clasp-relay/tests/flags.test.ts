import { describe, it, expect } from 'vitest'
import { execFileSync } from 'child_process'
import { join } from 'path'
import { RelayBuilder } from '@clasp-to/sdk'
import { resolveBinary } from '../src/index'

/** Resolve the relay binary from the repo build output or PATH. */
const RELAY_BIN = (() => {
  const repoRoot = join(__dirname, '..', '..', '..', '..', '..')
  for (const profile of ['release', 'debug']) {
    try {
      return resolveBinary(join(repoRoot, 'deploy', 'relay', 'target', profile, 'clasp-relay'))
    } catch { /* try next */ }
  }
  try { return resolveBinary() } catch { return null }
})()

const describeWithBinary = RELAY_BIN ? describe : describe.skip

/**
 * The builder emitted flags the relay did not have (`--log-level`,
 * `--journal-batch-size`, `--journal-flush-ms`), so the relay refused to
 * start. Every flag a builder with every option set emits must be one the
 * relay binary lists in its help.
 */
describeWithBinary('relay: builder flags', () => {
  it('every flag the builder emits is one the relay has', () => {
    const help = execFileSync(RELAY_BIN!, ['--help'], { encoding: 'utf8' })
    const known = new Set(help.match(/--[a-z0-9-]+/g))
    const everything = new RelayBuilder()
      .port(7330).host('0.0.0.0').name('n').authPort(7350).adminPort(7370).noGuest().noRegister()
      .corsOrigin('*').adminTokenPath('t').tokenTtl(1).maxSessions(1).sessionTimeout(1)
      .paramTtl(1).signalTtl(1).noTtl().verbose()
      .persist('p', { interval: 1 }).journal('j').tls('c', 'k')
      .appConfig('a.json').rules('r.json')
      .capabilityTokens({ trustAnchors: ['x'], maxDepth: 1 }).entityRegistry('e')
      .mqtt(1883, { namespace: '/m', allowPlaintext: true })
      .osc(9000, { namespace: '/o', allowUnauthenticated: true })
      .quic(7331, 'c', 'k')
      .federation({ hub: 'ws://h', id: 'i', namespaces: ['/a/**'], token: 't' })
      .rendezvous({ port: 7340, ttl: 1 }).drainTimeout(1).healthPort(1).healthHost('h')
    const emitted = [
      ...everything.toArgs({ inlinePaths: true }),
      ...new RelayBuilder().journal('memory').toArgs(),
    ].filter(a => a.startsWith('--'))
    expect(emitted.length).toBeGreaterThan(40)
    expect(emitted.filter(flag => !known.has(flag))).toEqual([])
  })
})
