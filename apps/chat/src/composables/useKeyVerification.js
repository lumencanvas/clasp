import { ref } from 'vue'
import { ADDR } from '../lib/constants.js'
import { keyStore } from '../lib/keyStore.js'

/**
 * TOFU (Trust On First Use) warnings for members' identity keys.
 *
 * The E2E session pins each member's identity key the first time it sees
 * it (in the key store, `{room}:{userId}:identity`). When a member shows
 * up with another key, the session refuses it and reports it here; the
 * user can accept the new key, after which the session takes it the next
 * time that member announces itself.
 */

// Active key change warnings: Map<"roomId:userId", { userId, displayName, roomId, oldFingerprint, newFingerprint }>
const keyWarnings = ref(new Map())
// Dismissed warnings (acknowledged by user this session)
const dismissedWarnings = ref(new Set())
// Accepted key changes: "roomId:userId:fingerprint"
const acceptedChanges = new Set()

/** Record that a member's identity key changed and was refused. */
function reportKeyChange(roomId, userId, oldFingerprint, newFingerprint, displayName) {
  const warningKey = `${roomId}:${userId}`
  keyWarnings.value = new Map(keyWarnings.value).set(warningKey, {
    userId,
    displayName: displayName || userId,
    roomId,
    oldFingerprint,
    newFingerprint,
    timestamp: Date.now(),
  })
}

/** Whether the user accepted this new key for the member. */
function isChangeAccepted(roomId, userId, fingerprint) {
  return acceptedChanges.has(`${roomId}:${userId}:${fingerprint}`)
}

/** Accept a changed key; the session pins it the next time it sees it. */
function acceptKeyChange(roomId, userId) {
  const warningKey = `${roomId}:${userId}`
  const warning = keyWarnings.value.get(warningKey)
  if (!warning) return
  acceptedChanges.add(`${roomId}:${userId}:${warning.newFingerprint}`)
  const next = new Map(keyWarnings.value)
  next.delete(warningKey)
  keyWarnings.value = next
  dismissedWarnings.value = new Set(dismissedWarnings.value).add(warningKey)
}

/** Dismiss a warning without accepting the new key. */
function dismissWarning(roomId, userId) {
  const warningKey = `${roomId}:${userId}`
  const next = new Map(keyWarnings.value)
  next.delete(warningKey)
  keyWarnings.value = next
  dismissedWarnings.value = new Set(dismissedWarnings.value).add(warningKey)
}

/** The pinned identity key fingerprint of a member (for safety numbers). */
async function getStoredFingerprint(roomId, userId) {
  try {
    const record = await keyStore().loadTofuRecord(`${ADDR.ROOM}/${roomId}:${userId}:identity`)
    return record?.fingerprint ?? null
  } catch {
    return null
  }
}

/** Active warnings for a room. */
function getRoomWarnings(roomId) {
  const warnings = []
  for (const [key, warning] of keyWarnings.value) {
    if (warning.roomId === roomId && !dismissedWarnings.value.has(key)) {
      warnings.push(warning)
    }
  }
  return warnings
}

export function useKeyVerification() {
  return {
    keyWarnings,
    reportKeyChange,
    isChangeAccepted,
    acceptKeyChange,
    dismissWarning,
    getStoredFingerprint,
    getRoomWarnings,
  }
}
