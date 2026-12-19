/**
 * Easy Client SDK -- encrypted rooms example
 *
 * Demonstrates E2E encrypted rooms, key rotation, and TOFU verification
 * using @clasp-to/sdk.
 *
 * Give every room a password: without one, anyone who can write under the
 * room's path can join it and read everything. A member that joins does not
 * get what was sent before it joined.
 *
 * Usage:
 *   npm install @clasp-to/sdk
 *   node easy-client-rooms.js
 */

import clasp from '@clasp-to/sdk'

const CLASP_URL = process.env.CLASP_URL || 'ws://localhost:7330'

// --- Two clients simulating Alice and Bob -----------------------------------

const sleep = (ms) => new Promise(r => setTimeout(r, ms))

const alice = await clasp(CLASP_URL, { name: 'Alice' })
const bob = await clasp(CLASP_URL, { name: 'Bob' })
console.log('Alice and Bob connected')

// --- Encrypted room ---------------------------------------------------------

console.log('\n--- Encrypted Room ---')

const password = process.env.ROOM_PASSWORD || 'use a long random secret here'

const aliceRoom = await alice.room('/chat/private', { password })
const bobRoom = await bob.room('/chat/private', { password })

// What this member cannot decrypt (sent before it joined, say) arrives as the
// encrypted envelope
const unreadable = (msg) => msg?._e2e === 1

bobRoom.on('/chat/private/messages/**', (msg) => {
  if (unreadable(msg)) return
  console.log('Bob received:', msg)
})

// The members exchange the key when they join; give that a moment
await sleep(500)

await aliceRoom.set('/chat/private/messages/1', {
  text: 'Hello Bob!',
  from: 'alice',
  ts: Date.now(),
})
console.log('Alice sent encrypted message')

// Plaintext is refused where encryption was asked for
try {
  alice.stream('/chat/private/cursor', { x: 1, y: 2 })
} catch (err) {
  console.log(err.message)
}

// --- Key rotation -----------------------------------------------------------

console.log('\n--- Key Rotation ---')

const aliceSecure = await alice.room('/chat/secure', { password, rotateKeys: '1h' })
const bobSecure = await bob.room('/chat/secure', { password, rotateKeys: '1h' })

bobSecure.on('/chat/secure/messages/**', (msg) => {
  if (unreadable(msg)) return
  console.log('Bob (secure):', msg)
})

await sleep(500)

await aliceSecure.set('/chat/secure/messages/1', { text: 'Rotating keys!' })

// Manual key rotation
await aliceSecure.rotateKey()
console.log('Key rotated')
// Bob cannot read what arrives before the new key does
await sleep(200)

await aliceSecure.set('/chat/secure/messages/2', { text: 'After rotation' })

// --- TOFU verification ------------------------------------------------------

console.log('\n--- TOFU Verification ---')

const aliceVerified = await alice.room('/chat/verified', {
  password,
  onKeyChange: (peerId, oldFingerprint, newFingerprint) => {
    console.log(`Key changed for ${peerId}`)
    console.log(`  Old: ${oldFingerprint}`)
    console.log(`  New: ${newFingerprint}`)
    return true // accept the new key
  },
})

const bobVerified = await bob.room('/chat/verified', {
  password,
  onKeyChange: (peerId, oldFingerprint, newFingerprint) => {
    console.log(`Bob: key changed for ${peerId}`)
    return true
  },
})

await sleep(500)
await aliceVerified.set('/chat/verified/hello', { text: 'TOFU active' })
console.log('TOFU room message sent')

// --- Cleanup ----------------------------------------------------------------

await sleep(1000)

alice.destroyRoom('/chat/private')
alice.destroyRoom('/chat/secure')
alice.destroyRoom('/chat/verified')

alice.close()
bob.close()
console.log('\nDone')
