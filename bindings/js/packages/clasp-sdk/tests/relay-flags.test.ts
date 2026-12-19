// RelayBuilder output the 5.0 relay accepts.

import { describe, expect, it } from 'vitest'
import { RelayBuilder } from '../src/relay'

describe('RelayBuilder for the 5.0 relay', () => {
  it('tls() turns on wss, unless a proxy ends TLS', () => {
    expect(new RelayBuilder().tls('c.pem', 'k.pem').toArgs()).toContain('--ws-tls')
    expect(new RelayBuilder().tls('c.pem', 'k.pem', { websocket: false }).toArgs()).not.toContain('--ws-tls')
    expect(RelayBuilder.fromConfig({ cert: 'c.pem', key: 'k.pem' }).toArgs()).toContain('--ws-tls')
  })

  it('a QUIC certificate alone does not turn on wss', () => {
    expect(new RelayBuilder().quic(7331, 'c.pem', 'k.pem').toArgs()).not.toContain('--ws-tls')
  })

  it('keeps port 0 instead of dropping it', () => {
    expect(new RelayBuilder().port(0).toArgs()).toEqual(['--ws-port', '0'])
  })

  it('passes the admin port', () => {
    expect(new RelayBuilder().adminPort(7370).toArgs()).toEqual(['--admin-port', '7370'])
  })

  it('toKubernetes() passes settings as flags, which is all the relay reads', () => {
    const yaml = new RelayBuilder().authPort(7350).noGuest().noRegister().logLevel('warn').toKubernetes()
    expect(yaml).toContain('        args:\n        - "--auth-port"\n        - "7350"\n        - "--no-guest"\n        - "--no-register"')
    expect(yaml).toContain('        env:\n        - name: RUST_LOG\n          value: "warn"')
    expect(yaml).not.toContain('CLASP_')
  })
})
