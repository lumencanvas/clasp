// E2E Encrypted Signals Example
//
// Demonstrates @clasp-to/crypto: one client makes a group key, a second one
// asks for it, and the router sees only encrypted envelopes. (It does see
// addresses, sizes and timing.)
//
// Usage:
//   npm install @clasp-to/core @clasp-to/crypto
//   node encrypted-signals.js

import { Clasp } from '@clasp-to/core'
import { CryptoClient, MemoryKeyStore } from '@clasp-to/crypto'

const CLASP_URL = process.env.CLASP_URL || 'ws://localhost:7330'
const BASE = '/myapp/signals'

// Every member must use the same secret. Without one, anyone who can write
// under BASE gets the key.
const PASSWORD = process.env.ROOM_PASSWORD || 'use a long random secret here'

const sleep = (ms) => new Promise((r) => setTimeout(r, ms))

async function member(identityId, onGroupKey) {
  const client = await Clasp.builder(CLASP_URL).withName(identityId).connect()
  const crypto = new CryptoClient(client, { identityId, store: new MemoryKeyStore() })
  const session = crypto.session(BASE, { passwordHash: PASSWORD, onGroupKey })
  await session.start()
  return { client, crypto, session }
}

async function main() {
  // The first member makes the key
  const alice = await member('alice')
  await alice.session.enableEncryption()

  // The second asks for it and waits
  let gotKey
  const key = new Promise((resolve) => (gotKey = resolve))
  const bob = await member('bob', gotKey)

  // Until the key is there, sending fails instead of going out in plaintext
  await bob.crypto.set(`${BASE}/early`, 1).catch((err) => console.log(err.message))

  await bob.session.requestGroupKey()
  await key
  console.log('Bob has the group key')

  bob.crypto.subscribe(`${BASE}/*`, (value, address) => {
    console.log(`Bob reads     ${address} =`, value)
  })

  // Somebody without the key
  const outsider = await Clasp.builder(CLASP_URL).withName('outsider').connect()
  outsider.on(`${BASE}/*`, (value, address) => {
    console.log(`Outsider sees ${address} =`, JSON.stringify(value).slice(0, 60) + '...')
  })
  await sleep(200)

  await alice.crypto.set(`${BASE}/fader`, 0.75)
  await alice.crypto.emit(`${BASE}/trigger`, { note: 60, velocity: 127 })
  await sleep(500)

  for (const { crypto, client } of [alice, bob]) {
    crypto.close()
    client.close()
  }
  outsider.close()
}

main().catch((err) => {
  console.error(err)
  process.exit(1)
})
