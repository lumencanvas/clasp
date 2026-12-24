// Trust rules of the E2E session, wire v2 (the Rust crate's
// tests/e2e_v2_session_test.rs checks the same rules): signed and addressed
// key exchange, no group key replacement from strangers, rotations that do
// reach members, envelopes bound to address and sender, and a password gate
// that never publishes the password.
import { describe, it, expect } from 'vitest'
import { E2ESession, type ClaspLike } from '../src/protocol'
import { MemoryKeyStore } from '../src/storage'
import { generateECDHKeyPair, exportKey, fingerprint } from '../src/primitives'
import { announceInput, passwordProof, generateIdentityKeyPair, publicJwk, signB64, WIRE_VERSION } from '../src/wire'
import type { KeyExchangeMessage, PublicKeyAnnouncement } from '../src/signed'

const ROOM = '/rooms/r1'
const MSG = '/rooms/r1/msg'

type Handler = (data: unknown, address: string) => void

/** Clients on one bus see each other's sets and emits; `log` records them. */
function createBus() {
  const subs: { pattern: string; cb: Handler }[] = []
  const log: { address: string; value: unknown }[] = []
  const matches = (pattern: string, address: string) =>
    pattern === address ||
    (pattern.endsWith('/*') &&
      address.startsWith(pattern.slice(0, -1)) &&
      !address.slice(pattern.length - 1).includes('/'))
  const publish = (address: string, value: unknown) => {
    log.push({ address, value })
    for (const s of [...subs]) if (matches(s.pattern, address)) s.cb(value, address)
  }
  const client = (): ClaspLike => ({
    connected: true,
    set: publish,
    emit: publish,
    subscribe(pattern, cb) {
      const entry = { pattern, cb }
      subs.push(entry)
      return () => subs.splice(subs.indexOf(entry), 1)
    },
  })
  return { client, log, deliver: publish }
}

const settle = () => new Promise((r) => setTimeout(r, 60))

async function member(bus: ReturnType<typeof createBus>, id: string, passwordHash?: string) {
  const s = new E2ESession(bus.client(), { identityId: id, basePath: ROOM, store: new MemoryKeyStore(), passwordHash })
  await s.start()
  return s
}

async function reads(reader: E2ESession, writer: E2ESession, text: string) {
  const env = await writer.encrypt(MSG, text)
  return (await reader.decrypt(MSG, env!)) === text
}

function keyexTo(bus: ReturnType<typeof createBus>, peer: string): KeyExchangeMessage[] {
  return bus.log.filter((e) => e.address === `${ROOM}/_e2e/keyex/${peer}`).map((e) => e.value as KeyExchangeMessage)
}

describe('E2ESession wire v2', () => {
  it('members exchange a key and read each other', async () => {
    const bus = createBus()
    const alice = await member(bus, 'alice')
    await alice.enableEncryption()
    const bob = await member(bus, 'bob')
    await bob.requestGroupKey()
    await settle()
    expect(bob.encrypted).toBe(true)
    expect(await reads(bob, alice, 'hi bob')).toBe(true)
    expect(await reads(alice, bob, 'hi alice')).toBe(true)
  })

  it('onGroupKey reports each group key received from a peer', async () => {
    const bus = createBus()
    const alice = await member(bus, 'alice')
    await alice.enableEncryption()
    let received = 0
    const bob = new E2ESession(bus.client(), {
      identityId: 'bob',
      basePath: ROOM,
      store: new MemoryKeyStore(),
      onGroupKey: () => { received++ },
    })
    await bob.start()
    await bob.requestGroupKey()
    await settle()
    expect(received).toBe(1)
    await alice.rotateKey()
    await settle()
    expect(received).toBe(2)
  })

  it('a rotation from a member reaches the others', async () => {
    const bus = createBus()
    const alice = await member(bus, 'alice')
    await alice.enableEncryption()
    const bob = await member(bus, 'bob')
    await bob.requestGroupKey()
    await settle()
    await alice.rotateKey()
    await settle()
    expect(await reads(bob, alice, 'after rotation')).toBe(true)
  })

  it('an older key does not replace a newer one', async () => {
    // Alice and Bob on separate buses; messages are forwarded by hand so
    // Bob sees the second rotation before the first.
    const a = createBus()
    const b = createBus()
    const alice = await member(a, 'alice')
    await alice.enableEncryption()
    const bob = await member(b, 'bob')
    await bob.requestGroupKey()
    a.deliver(`${ROOM}/_e2e/pubkey/bob`, b.log.find((e) => e.address === `${ROOM}/_e2e/pubkey/bob`)!.value)
    await settle()
    b.deliver(`${ROOM}/_e2e/keyex/bob`, keyexTo(a, 'bob')[0])
    await settle()
    await alice.rotateKey()
    await alice.rotateKey()
    await settle()
    const [, first, second] = keyexTo(a, 'bob')
    b.deliver(`${ROOM}/_e2e/keyex/bob`, second)
    await settle()
    b.deliver(`${ROOM}/_e2e/keyex/bob`, first)
    await settle()
    expect(await reads(bob, alice, 'newest key')).toBe(true)
  })

  it('a stranger cannot replace the group key', async () => {
    const bus = createBus()
    const alice = await member(bus, 'alice')
    await alice.enableEncryption()
    const bob = await member(bus, 'bob')
    await bob.requestGroupKey()
    await settle()
    const bobAnn = bus.log.find((e) => e.address === `${ROOM}/_e2e/pubkey/bob`)!.value

    // Mallory, on her own bus, seals a key of hers for Bob's ECDH key and
    // sends it to Bob only: Bob has never pinned her.
    const side = createBus()
    const mallory = await member(side, 'mallory')
    await mallory.enableEncryption()
    side.deliver(`${ROOM}/_e2e/pubkey/bob`, bobAnn)
    await settle()
    await mallory.rotateKey()
    await settle()
    const forged = keyexTo(side, 'bob')
    expect(forged.length).toBe(2)
    for (const msg of forged) bus.deliver(`${ROOM}/_e2e/keyex/bob`, msg)
    await settle()
    expect(await reads(bob, alice, "still alice's key")).toBe(true)
  })

  it('a tampered or misaddressed key exchange is refused', async () => {
    const bus = createBus()
    const alice = await member(bus, 'alice')
    await alice.enableEncryption()
    const side = createBus()
    const bob = await member(side, 'bob')
    const carol = await member(side, 'carol')
    await bob.requestGroupKey()
    const bobAnn = side.log.find((e) => e.address === `${ROOM}/_e2e/pubkey/bob`)!.value
    bus.deliver(`${ROOM}/_e2e/pubkey/bob`, bobAnn)
    await settle()
    const [msg] = keyexTo(bus, 'bob')
    for (const bad of [{ ...msg, fromId: 'carol' }, { ...msg, timestamp: msg.timestamp + 1 }]) {
      side.deliver(`${ROOM}/_e2e/keyex/bob`, bad)
    }
    side.deliver(`${ROOM}/_e2e/keyex/carol`, msg)
    await settle()
    expect(bob.encrypted).toBe(false)
    expect(carol.encrypted).toBe(false)
    side.deliver(`${ROOM}/_e2e/keyex/bob`, msg)
    await settle()
    expect(bob.encrypted).toBe(true)
  })

  it('an envelope moved or reattributed does not decrypt', async () => {
    const bus = createBus()
    const alice = await member(bus, 'alice')
    await alice.enableEncryption()
    const bob = await member(bus, 'bob')
    await bob.requestGroupKey()
    await settle()
    const env = (await alice.encrypt(MSG, 'for /msg from alice'))!
    expect(await bob.decrypt('/rooms/r1/other', env)).toBeNull()
    expect(await bob.decrypt(MSG, { ...env, from: 'carol' })).toBeNull()
    expect(await bob.decrypt(MSG, { ...env, v: 1 })).toBeNull()
    expect(await bob.decrypt(MSG, env)).toBe('for /msg from alice')
  })

  it('the identity key survives a restart', async () => {
    const store = new MemoryKeyStore()
    const bus = createBus()
    const first = new E2ESession(bus.client(), { identityId: 'bob', basePath: ROOM, store })
    await first.start()
    const fp = await first.identityFingerprint()
    first.destroy()
    const again = new E2ESession(bus.client(), { identityId: 'bob', basePath: ROOM, store })
    await again.start()
    expect(await again.identityFingerprint()).toBe(fp)
  })

  it('a password room gives and takes keys only with the password, which is never published', async () => {
    const bus = createBus()
    const alice = await member(bus, 'alice', 'pw')
    await alice.enableEncryption()
    const mallory = await member(bus, 'mallory')
    await mallory.enableEncryption()
    const eve = await member(bus, 'eve', 'guess')
    await eve.requestGroupKey()
    const bob = await member(bus, 'bob', 'pw')
    await bob.requestGroupKey()
    await settle()

    expect(eve.encrypted).toBe(false)
    expect(keyexTo(bus, 'eve').filter((m) => m.fromId === 'alice').length).toBe(0)
    // Mallory (no gate) did send Bob a key; Bob refused it for lack of a proof.
    expect(keyexTo(bus, 'bob').some((m) => m.fromId === 'mallory')).toBe(true)
    expect(await reads(bob, alice, 'gated')).toBe(true)
    expect(await reads(mallory, alice, 'gated')).toBe(false)
    expect(JSON.stringify(bus.log)).not.toContain('"pw"')
    expect(bus.log.some((e) => e.address.includes('/_e2e/proof/'))).toBe(false)
  })

  it('a copied password proof does not pass for another announcement', async () => {
    const bus = createBus()
    const alice = await member(bus, 'alice', 'pw')
    await alice.enableEncryption()
    const side = createBus()
    const bob = await member(side, 'bob', 'pw')
    await bob.requestGroupKey()
    const bobs = side.log.find((e) => e.address === `${ROOM}/_e2e/pubkey/bob`)!.value as PublicKeyAnnouncement

    // Mallory announces as "bob" with her own keys and Bob's proof, signed by her.
    const id = await generateIdentityKeyPair()
    const ecdh = await generateECDHKeyPair()
    const publicKey = await exportKey(ecdh.publicKey)
    const timestamp = Date.now()
    const input = announceInput(ROOM, 'bob', timestamp, await fingerprint(publicKey), bobs.proof!)
    const hers: PublicKeyAnnouncement = {
      v: WIRE_VERSION,
      publicKey,
      identityKey: publicJwk(await exportKey(id.privateKey)),
      timestamp,
      proof: bobs.proof,
      sig: await signB64(id.privateKey, input),
    }
    expect(hers.proof).not.toBe(await passwordProof('pw', announceInput(ROOM, 'bob', timestamp, await fingerprint(publicKey))))
    bus.deliver(`${ROOM}/_e2e/pubkey/bob`, hers)
    await settle()
    expect(keyexTo(bus, 'bob').length).toBe(0)
  })
})
