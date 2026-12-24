import { hashPassword, generateSalt, arrayBufferToBase64 } from './crypto.js'

/**
 * Room passwords.
 *
 * The room secret is PBKDF2(password, salt). Members keep it to themselves:
 * it gates the room's E2E key exchange (each message carries an HMAC proof
 * of it). Room meta publishes only the salt and `passwordCheck`, a hash of
 * the secret, so a joiner can tell a wrong password at once. Anyone who
 * reads the meta can still try passwords offline against the check, at
 * PBKDF2's cost, so a room password should not be a short word.
 */

/** The value room meta publishes for a secret. */
export async function passwordCheck(secret) {
  const data = new TextEncoder().encode(`clasp-chat-room-check\n${secret}`)
  return arrayBufferToBase64(await crypto.subtle.digest('SHA-256', data))
}

/** A new room password: the meta fields to publish and the secret to keep. */
export async function newRoomPassword(password) {
  const passwordSalt = generateSalt()
  const secret = await hashPassword(password, passwordSalt)
  return { passwordSalt, passwordCheck: await passwordCheck(secret), secret }
}

/** Whether room meta asks for a password. */
export function isPasswordProtected(meta) {
  return !!(meta && meta.passwordCheck && meta.passwordSalt)
}

/**
 * The room secret for `password`, or null if the password is wrong.
 * A room without a password gives null as well.
 */
export async function roomSecret(meta, password) {
  if (!isPasswordProtected(meta) || !password) return null
  const secret = await hashPassword(password, meta.passwordSalt)
  return (await passwordCheck(secret)) === meta.passwordCheck ? secret : null
}
