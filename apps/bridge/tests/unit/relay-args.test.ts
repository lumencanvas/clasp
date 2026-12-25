import { describe, expect, it } from 'vitest'
import { relayArgs, codeOf } from '../../electron/ipc/relay-args.js'

const DIR = '/data/studio/s1'
const flag = (args: string[], name: string) => {
  const i = args.indexOf(name)
  return i < 0 ? undefined : args[i + 1]
}

describe('relayArgs', () => {
  it('runs a plain Studio with no limits and no forgetting', () => {
    const { args, files } = relayArgs({ name: 'My Studio', address: 'localhost:7330' }, DIR)
    expect(args.slice(0, 6)).toEqual(['--host', '127.0.0.1', '--ws-port', '7330', '--name', 'My Studio'])
    expect(flag(args, '--rate-limit')).toBe('0')
    expect(args).toContain('--no-ttl')
    expect(args).not.toContain('--auth-port')
    expect(files).toEqual([])
  })

  it('turns the code into an admin token file, with no sign-ups or guests', () => {
    const { args, files, authPort } = relayArgs({ address: '0.0.0.0:7330', authEnabled: true, token: 'abc123' }, DIR)
    expect(authPort).toBe(7350)
    expect(flag(args, '--auth-port')).toBe('7350')
    expect(flag(args, '--admin-token')).toBe(`${DIR}/code`)
    expect(files[0]).toEqual({ path: `${DIR}/code`, content: 'cpsk_abc123\n', mode: 0o600 })
    expect(args).toContain('--no-register')
    expect(args).toContain('--no-guest')
  })

  it('takes the first token of an older token list as the code', () => {
    expect(codeOf({ authEnabled: true, tokenFileContent: '# mine\ncpsk_one read:/**\ncpsk_two' })).toBe('cpsk_one')
    expect(codeOf({ authEnabled: false, token: 'x' })).toBeUndefined()
  })

  it('writes rules and access files and opens sign-ups only when asked', () => {
    const { args, files } = relayArgs(
      { address: 'localhost:7330', token: 'cpsk_x', useRules: true, rulesContent: '{"rules":[]}', useAppConfig: true, appConfigContent: '{}', allowSignups: true },
      DIR
    )
    expect(flag(args, '--rules')).toBe(`${DIR}/rules.json`)
    expect(flag(args, '--app-config')).toBe(`${DIR}/app-config.json`)
    expect(args).not.toContain('--no-register')
    expect(args).toContain('--no-guest')
    expect(files.map((f: any) => f.path)).toEqual([`${DIR}/code`, `${DIR}/app-config.json`, `${DIR}/rules.json`])
  })

  it('opens MQTT and OSC doors, letting sensors in on a Studio with a code', () => {
    const { args } = relayArgs(
      { address: 'localhost:7330', token: 'cpsk_x', mqttBridgeEnabled: true, mqttBridgePort: 1884, oscBridgeEnabled: true },
      DIR
    )
    expect(flag(args, '--mqtt-port')).toBe('1884')
    expect(args).toContain('--allow-plaintext-mqtt')
    expect(args).toContain('--allow-anonymous-mqtt')
    expect(flag(args, '--osc-port')).toBe('8000')
    expect(args).toContain('--allow-unauthenticated-osc')
  })

  it('keeps values in a journal or DefraDB, and snapshots', () => {
    expect(flag(relayArgs({ journalEnabled: true }, DIR).args, '--journal')).toBe(`${DIR}/journal.db`)
    const defra = relayArgs({ journalEnabled: true, journalBackend: 'defra', defraUrl: 'http://localhost:9181' }, DIR).args
    expect(flag(defra, '--journal-backend')).toBe('defra')
    expect(flag(defra, '--defra-url')).toBe('http://localhost:9181')
    // Without --journal the relay never turns the journal on.
    expect(defra).toContain('--journal')
    expect(flag(relayArgs({ persistEnabled: true }, DIR).args, '--persist')).toBe(`${DIR}/state.json`)
    const ttl = relayArgs({ paramTtl: 60 }, DIR).args
    expect(flag(ttl, '--param-ttl')).toBe('60')
    expect(ttl).not.toContain('--no-ttl')
  })

  it('names what cannot work', () => {
    expect(() => relayArgs({ quicEnabled: true }, DIR)).toThrow(/certificate/)
    expect(() => relayArgs({ journalEnabled: true, journalBackend: 'defra' }, DIR)).toThrow(/DefraDB/)
    expect(() => relayArgs({ federationEnabled: true }, DIR)).toThrow(/hub/)
  })

  it('keeps typed text that starts with a dash in its flag', () => {
    const { args } = relayArgs({ name: '--persist', federationEnabled: true, federationHub: '-x' }, DIR)
    expect(args).toContain('--name=--persist')
    expect(args).toContain('--federation-hub=-x')
    expect(flag(relayArgs({ name: 'Plain' }, DIR).args, '--name')).toBe('Plain')
  })

  it('starts a 4.5 Studio that ran a rendezvous server, and says it does not', () => {
    const { args, notes } = relayArgs({ rendezvousPort: 7340 }, DIR)
    expect(args).not.toContain('--rendezvous-port')
    expect(notes[0]).toMatch(/rendezvous/)
    expect(relayArgs({}, DIR).notes).toEqual([])
  })

  it('serves the console on this computer only', () => {
    const { args } = relayArgs({ consoleEnabled: true }, DIR)
    expect(flag(args, '--console-bind')).toBe('127.0.0.1:7380')
    expect(flag(args, '--console-data')).toBe(`${DIR}/console`)
  })
})

describe('relay args: access needs a code', () => {
  it('refuses access settings on a Studio with no code', () => {
    expect(() => relayArgs({ address: 'localhost:7330', useAppConfig: true, appConfigContent: '{}' }, '/tmp/s')).toThrow(/code/)
  })
})
