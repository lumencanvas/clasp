import { ref } from 'vue'
import { E2ESession } from '@clasp-to/crypto'
import { useClasp } from './useClasp.js'
import { useIdentity } from './useIdentity.js'
import { useKeyVerification } from './useKeyVerification.js'
import { ADDR } from '../lib/constants.js'
import { keyStore } from '../lib/keyStore.js'
import { saveCryptoKey, loadCryptoKey } from '../lib/storage.js'

/**
 * Room E2E encryption on @clasp-to/crypto (wire v2).
 *
 * One E2ESession per open room, under `/chat/room/{roomId}`: signed and
 * addressed key exchange on `{room}/_e2e/...`, TOFU on each member's
 * identity key, envelopes bound to the address and the sender. In a
 * password room the session holds the room secret (see lib/roomPassword.js)
 * and gives or takes the key only with a proof of it.
 */

// Announcements and key exchange messages older than this are ignored.
const MAX_MESSAGE_AGE = 10 * 60 * 1000

// Rooms whose meta says they are encrypted
const encryptedRooms = ref(new Set())
// Rooms this client holds the group key for
const keyedRooms = ref(new Set())
// roomId -> Promise<E2ESession>
const sessions = new Map()

function addTo(setRef, roomId) {
  if (setRef.value.has(roomId)) return
  setRef.value = new Set(setRef.value).add(roomId)
}

function claspLike() {
  const { set, emit, subscribe, connected } = useClasp()
  return {
    get connected() { return connected.value },
    set,
    emit,
    subscribe,
  }
}

const secretId = (roomId) => `${roomId}:secret`

async function openSession(roomId) {
  const { userId } = useIdentity()
  const { reportKeyChange, isChangeAccepted } = useKeyVerification()
  const secret = await loadCryptoKey(secretId(roomId)).catch(() => null)
  const session = new E2ESession(claspLike(), {
    identityId: userId.value,
    basePath: `${ADDR.ROOM}/${roomId}`,
    store: keyStore(),
    passwordHash: secret || undefined,
    maxAnnouncementAge: MAX_MESSAGE_AGE,
    onKeyChange: (peerId, oldFingerprint, newFingerprint) => {
      if (isChangeAccepted(roomId, peerId, newFingerprint)) return true
      reportKeyChange(roomId, peerId, oldFingerprint, newFingerprint)
      return false
    },
    onGroupKey: () => addTo(keyedRooms, roomId),
  })
  await session.start()
  if (session.encrypted) addTo(keyedRooms, roomId)
  return session
}

/** The room's session, opened on first use. */
function session(roomId) {
  let opening = sessions.get(roomId)
  if (!opening) {
    opening = openSession(roomId)
    sessions.set(roomId, opening)
    opening.catch(() => {
      if (sessions.get(roomId) === opening) sessions.delete(roomId)
    })
  }
  return opening
}

/** Close the room's session. Its keys stay in the key store. */
function closeRoom(roomId) {
  const opening = sessions.get(roomId)
  if (!opening) return
  sessions.delete(roomId)
  opening.then((s) => s.destroy(), () => {})
}

/** Close every session (on logout or when local data is deleted). */
function closeAll() {
  for (const roomId of [...sessions.keys()]) closeRoom(roomId)
  encryptedRooms.value = new Set()
  keyedRooms.value = new Set()
}

/**
 * Make a new group key for the room and announce this member. Used when a
 * room is created encrypted or encryption is turned on.
 */
async function enableEncryption(roomId) {
  const s = await session(roomId)
  await s.enableEncryption()
  addTo(encryptedRooms, roomId)
  addTo(keyedRooms, roomId)
}

/** Open the room's session; true if a group key is held for it. */
async function loadRoomKey(roomId) {
  const s = await session(roomId)
  return s.encrypted
}

/** Announce this member so others send the group key. */
async function requestRoomKey(roomId) {
  const s = await session(roomId)
  await s.requestGroupKey()
}

/**
 * Take part in the room's key exchange until the returned function is
 * called (on leaving the room).
 */
function subscribeKeyExchange(roomId) {
  session(roomId).catch((e) => console.warn(`[crypto] Could not open room ${roomId}:`, e))
  return () => closeRoom(roomId)
}

/** Keep the room secret for a password room, and use it from now on. */
async function setRoomSecret(roomId, secret) {
  await saveCryptoKey(secretId(roomId), secret)
  if (sessions.has(roomId)) {
    closeRoom(roomId)
    await session(roomId)
  }
}

/** Encrypt `value` (any JSON value) for `address`; null without a key. */
async function encrypt(roomId, address, value) {
  const s = await session(roomId)
  return s.encrypt(address, JSON.stringify(value))
}

/** Decrypt an envelope received at `address`; null if it cannot be read. */
async function decrypt(roomId, address, envelope) {
  const s = await session(roomId)
  const text = await s.decrypt(address, envelope)
  if (text === null) return null
  try {
    return JSON.parse(text)
  } catch {
    return null
  }
}

/** Whether a received value is an E2E envelope. */
function isEnvelope(value) {
  return !!value && typeof value === 'object' && value._e2e === 1 &&
    typeof value.ct === 'string' && typeof value.iv === 'string'
}

/** Whether the room is encrypted (by its meta or because we turned it on). */
function isEncrypted(roomId) {
  return encryptedRooms.value.has(roomId)
}

/** Whether this client holds the room's group key. */
function hasKey(roomId) {
  return keyedRooms.value.has(roomId)
}

/** Mark a room as encrypted (its meta says so). */
function markEncrypted(roomId) {
  addTo(encryptedRooms, roomId)
}

/** Stop sending rotated keys to a member (after a ban). */
function removePeerKey(roomId, peerId) {
  const opening = sessions.get(roomId)
  if (opening) opening.then((s) => s.removePeer(peerId), () => {})
}

/** Make a new group key and send it to the members still in the room. */
async function rotateRoomKey(roomId) {
  const s = await session(roomId)
  await s.rotateKey()
}

export function useCrypto() {
  return {
    encryptedRooms,
    keyedRooms,
    enableEncryption,
    loadRoomKey,
    requestRoomKey,
    subscribeKeyExchange,
    setRoomSecret,
    encrypt,
    decrypt,
    isEnvelope,
    isEncrypted,
    hasKey,
    markEncrypted,
    rotateRoomKey,
    removePeerKey,
    closeRoom,
    closeAll,
  }
}
