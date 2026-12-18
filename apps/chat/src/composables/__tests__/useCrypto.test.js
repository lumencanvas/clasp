// Room E2E on @clasp-to/crypto v2, end to end: this client (useCrypto) and
// a peer (a plain E2ESession) on one in-memory bus, with real WebCrypto.
import { describe, it, expect, vi, beforeEach } from 'vitest'
import { ref } from 'vue'
import { E2ESession, MemoryKeyStore } from '@clasp-to/crypto'

const h = vi.hoisted(() => ({ subs: [], log: [], userId: null, store: null, saved: new Map() }))

function matches(pattern, address) {
  if (pattern === address) return true
  if (!pattern.endsWith('/*')) return false
  const prefix = pattern.slice(0, -1)
  return address.startsWith(prefix) && !address.slice(prefix.length).includes('/')
}

function publish(address, value) {
  h.log.push({ address, value })
  for (const s of [...h.subs]) if (matches(s.pattern, address)) s.cb(value, address)
}

function subscribe(pattern, cb) {
  const entry = { pattern, cb }
  h.subs.push(entry)
  return () => {
    const i = h.subs.indexOf(entry)
    if (i >= 0) h.subs.splice(i, 1)
  }
}

const connected = ref(true)

vi.mock('../useClasp.js', () => ({
  useClasp: () => ({ connected, set: publish, emit: publish, subscribe }),
}))
vi.mock('../useIdentity.js', () => ({
  useIdentity: () => ({ userId: h.userId }),
}))
vi.mock('../../lib/keyStore.js', () => ({
  keyStore: () => h.store,
}))
vi.mock('../../lib/storage.js', () => ({
  saveCryptoKey: vi.fn(async (id, key) => { h.saved.set(id, key) }),
  loadCryptoKey: vi.fn(async (id) => h.saved.get(id) ?? null),
}))

import { useCrypto } from '../useCrypto.js'
import { useKeyVerification } from '../useKeyVerification.js'
import { newRoomPassword, roomSecret, isPasswordProtected } from '../../lib/roomPassword.js'

const ROOM = 'r1'
const BASE = `/chat/room/${ROOM}`
const MESSAGES = `${BASE}/messages`

const settle = () => new Promise((r) => setTimeout(r, 80))

// Wait for a key exchange to land: a fixed sleep was flaky under load.
async function until(condition, ms = 3000) {
  const end = Date.now() + ms
  while (!condition() && Date.now() < end) await new Promise((r) => setTimeout(r, 10))
}

function peerClient() {
  return { connected: true, set: publish, emit: publish, subscribe }
}

async function peer(id, { secret, store = new MemoryKeyStore() } = {}) {
  const s = new E2ESession(peerClient(), {
    identityId: id,
    basePath: BASE,
    store,
    passwordHash: secret,
  })
  await s.start()
  return s
}

describe('useCrypto (wire v2)', () => {
  beforeEach(() => {
    useCrypto().closeAll()
    h.subs.length = 0
    h.log.length = 0
    h.saved.clear()
    h.store = new MemoryKeyStore()
    h.userId = ref('me')
  })

  it('a member who turns encryption on gives the key to a peer who asks', async () => {
    const { enableEncryption, encrypt, isEncrypted, hasKey } = useCrypto()
    await enableEncryption(ROOM)
    expect(isEncrypted(ROOM)).toBe(true)
    expect(hasKey(ROOM)).toBe(true)

    const bob = await peer('bob')
    await bob.requestGroupKey()
    await until(() => bob.encrypted)
    expect(bob.encrypted).toBe(true)

    const envelope = await encrypt(ROOM, MESSAGES, { text: 'hi bob', fromId: 's1' })
    expect(envelope).toMatchObject({ _e2e: 1, v: 2, from: 'me' })
    expect(JSON.parse(await bob.decrypt(MESSAGES, envelope))).toEqual({ text: 'hi bob', fromId: 's1' })
  })

  it('a joiner gets the key from a member and reads the room', async () => {
    const alice = await peer('alice')
    await alice.enableEncryption()

    const { loadRoomKey, requestRoomKey, hasKey, decrypt, keyedRooms } = useCrypto()
    expect(await loadRoomKey(ROOM)).toBe(false)
    await requestRoomKey(ROOM)
    await until(() => hasKey(ROOM) && keyedRooms.value.has(ROOM))
    expect(hasKey(ROOM)).toBe(true)
    expect(keyedRooms.value.has(ROOM)).toBe(true)

    const envelope = await alice.encrypt(MESSAGES, JSON.stringify({ text: 'welcome' }))
    expect(await decrypt(ROOM, MESSAGES, envelope)).toEqual({ text: 'welcome' })
  })

  it('without the key, a message cannot be encrypted and an envelope does not open', async () => {
    const alice = await peer('alice')
    await alice.enableEncryption()
    const { encrypt, decrypt } = useCrypto()
    expect(await encrypt(ROOM, MESSAGES, { text: 'x' })).toBeNull()
    const envelope = await alice.encrypt(MESSAGES, '"secret"')
    expect(await decrypt(ROOM, MESSAGES, envelope)).toBeNull()
  })

  it('an envelope moved to another address does not open', async () => {
    const { enableEncryption, encrypt, decrypt } = useCrypto()
    await enableEncryption(ROOM)
    const envelope = await encrypt(ROOM, MESSAGES, { text: 'here' })
    expect(await decrypt(ROOM, `${BASE}/other`, envelope)).toBeNull()
    expect(await decrypt(ROOM, MESSAGES, envelope)).toEqual({ text: 'here' })
  })

  it('isEnvelope tells envelopes from plain messages', () => {
    const { isEnvelope } = useCrypto()
    expect(isEnvelope({ _e2e: 1, v: 2, from: 'a', ct: 'x', iv: 'y' })).toBe(true)
    expect(isEnvelope({ text: 'hello', encrypted: true, iv: 'y' })).toBe(false)
    expect(isEnvelope(null)).toBe(false)
  })

  it('the key is kept across sessions in the key store', async () => {
    const { enableEncryption, encrypt, closeRoom, loadRoomKey } = useCrypto()
    await enableEncryption(ROOM)
    const envelope = await encrypt(ROOM, MESSAGES, { text: 'saved' })
    closeRoom(ROOM)
    await settle()
    expect(await loadRoomKey(ROOM)).toBe(true)
    expect(await useCrypto().decrypt(ROOM, MESSAGES, envelope)).toEqual({ text: 'saved' })
  })

  describe('password rooms', () => {
    it('the published fields check a password without giving out the secret', async () => {
      const { passwordSalt, passwordCheck, secret } = await newRoomPassword('correct horse')
      const meta = { name: 'ops', passwordSalt, passwordCheck }
      expect(isPasswordProtected(meta)).toBe(true)
      expect(await roomSecret(meta, 'correct horse')).toBe(secret)
      expect(await roomSecret(meta, 'wrong')).toBeNull()
      expect(passwordCheck).not.toBe(secret)
      expect(isPasswordProtected({ name: 'open' })).toBe(false)
    })

    it('a joiner with the secret gets the key; one without does not', async () => {
      const { secret } = await newRoomPassword('pw')
      const alice = await peer('alice', { secret })
      await alice.enableEncryption()

      // Without the secret: no key
      const { requestRoomKey, hasKey, setRoomSecret } = useCrypto()
      await requestRoomKey(ROOM)
      await settle()
      expect(hasKey(ROOM)).toBe(false)

      // With it: the key arrives
      await setRoomSecret(ROOM, secret)
      await requestRoomKey(ROOM)
      await settle()
      expect(hasKey(ROOM)).toBe(true)
    })

    it('a member with the secret gives the key only to peers who prove it', async () => {
      const { secret } = await newRoomPassword('pw')
      const { setRoomSecret, enableEncryption } = useCrypto()
      await setRoomSecret(ROOM, secret)
      await enableEncryption(ROOM)

      const eve = await peer('eve')
      await eve.requestGroupKey()
      const bob = await peer('bob', { secret })
      await bob.requestGroupKey()
      await settle()
      expect(eve.encrypted).toBe(false)
      expect(bob.encrypted).toBe(true)
    })

    it('nothing derived from the password is published by the key exchange', async () => {
      const { secret, passwordCheck } = await newRoomPassword('pw')
      const { setRoomSecret, enableEncryption } = useCrypto()
      await setRoomSecret(ROOM, secret)
      await enableEncryption(ROOM)
      const bob = await peer('bob', { secret })
      await bob.requestGroupKey()
      await settle()
      const wire = JSON.stringify(h.log)
      expect(wire).not.toContain(secret)
      expect(wire).not.toContain(passwordCheck)
      expect(h.log.some((e) => e.address.includes('/crypto/'))).toBe(false)
    })
  })

  describe('key changes', () => {
    it('a member who comes back with another identity key is refused and reported', async () => {
      const { enableEncryption } = useCrypto()
      const { getRoomWarnings, getStoredFingerprint, dismissWarning } = useKeyVerification()
      await enableEncryption(ROOM)

      const bob = await peer('bob')
      await bob.requestGroupKey()
      await settle()
      const pinned = await getStoredFingerprint(ROOM, 'bob')
      expect(pinned).toMatch(/^[0-9a-f]{4}( [0-9a-f]{4})+$/)

      // Same id, new identity key (another store)
      const impostor = await peer('bob')
      await impostor.requestGroupKey()
      await settle()
      expect(impostor.encrypted).toBe(false)
      const warnings = getRoomWarnings(ROOM)
      expect(warnings).toHaveLength(1)
      expect(warnings[0]).toMatchObject({ userId: 'bob', oldFingerprint: pinned })
      dismissWarning(ROOM, 'bob')
    })

    it('an accepted key change is taken the next time the member announces itself', async () => {
      const { enableEncryption } = useCrypto()
      const { getRoomWarnings, acceptKeyChange } = useKeyVerification()
      await enableEncryption(ROOM)
      const bob = await peer('bob')
      await bob.requestGroupKey()
      await settle()

      const newBob = await peer('bob')
      await newBob.requestGroupKey()
      await settle()
      expect(newBob.encrypted).toBe(false)
      acceptKeyChange(ROOM, 'bob')
      expect(getRoomWarnings(ROOM)).toHaveLength(0)

      await newBob.requestGroupKey()
      await settle()
      expect(newBob.encrypted).toBe(true)
    })
  })
})
