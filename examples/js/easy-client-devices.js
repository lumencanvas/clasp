/**
 * Easy Client SDK -- accounts and tokens example
 *
 * Demonstrates accounts on the relay's auth server with @clasp-to/sdk:
 * register, login, guests, connecting with a token, and logging out.
 *
 * The relay's app config decides what a token may do. A client cannot ask
 * for scopes. `{userId}` in a scope stands for the id of the user.
 *
 * Start a relay with auth first:
 *   echo '{"scopes":["read:/**","write:/users/{userId}/**"]}' > app-config.json
 *   clasp-relay --ws-port 7330 --auth-port 7350 --app-config app-config.json
 *
 * Usage:
 *   npm install @clasp-to/sdk
 *   node easy-client-devices.js
 *
 * Environment:
 *   CLASP_URL       the relay (ws://localhost:7330)
 *   CLASP_AUTH_URL  its auth server (the relay's port plus 20)
 */

import { Device, EasyClient, inferAuthUrl } from '@clasp-to/sdk'
import { Clasp } from '@clasp-to/core'

const CLASP_URL = process.env.CLASP_URL || 'ws://localhost:7330'
const AUTH_URL = process.env.CLASP_AUTH_URL || inferAuthUrl(CLASP_URL)

const sleep = (ms) => new Promise((r) => setTimeout(r, ms))

// A relay with auth refuses a connection without a token, so ask for one
// first, on a client that has not connected.
const accounts = new EasyClient(new Clasp(CLASP_URL), CLASP_URL, { authUrl: AUTH_URL })

// --- Register, or log in if the account exists ------------------------------

const credentials = { username: 'living-room', password: 'change me please' }
let hub
try {
  hub = await accounts.register(credentials)
  console.log('Registered', hub.name, hub.id)
} catch (err) {
  if (!err.message.includes('(409)')) throw err
  hub = await accounts.login(credentials)
  console.log('Logged in as', hub.name, hub.id)
}
// Undefined unless the relay issues signed tokens, which show their scopes.
console.log('Scopes the relay reports:', hub.scopes)

// --- Connect with its token -------------------------------------------------

const hubClient = await hub.connect()
await hubClient.set(`/users/${hub.id}/lamp`, 0.5)
console.log('Lamp:', await hubClient.get(`/users/${hub.id}/lamp`))

// --- A guest ----------------------------------------------------------------

const guest = await accounts.guest({ name: 'Visitor' })
const guestClient = await guest.connect()
console.log('Guest', guest.name, 'reads the lamp:', await guestClient.get(`/users/${hub.id}/lamp`))

// The guest may write only under its own id. A refused write does not throw;
// the client keeps the relay's answer.
await guestClient.set(`/users/${hub.id}/lamp`, 1)
await sleep(200)
console.log('Guest writing to the lamp:', guestClient.getLastError()?.message)

// Keep the id and the secret to be the same guest next time.
const sameGuest = await accounts.guest({ name: 'Visitor', userId: guest.id, guestSecret: guest.guestSecret })
console.log('Same guest:', sameGuest.id === guest.id)

// --- End the tokens ---------------------------------------------------------

await guest.logout()
await hub.logout()

hubClient.close()
guestClient.close()
console.log('Done')
