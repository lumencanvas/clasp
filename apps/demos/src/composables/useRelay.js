import { ref, shallowRef, readonly } from 'vue'
import { isRefusalError, lastErrorRefused } from './tokenRefusal.js'

const RELAY_URL = import.meta.env.VITE_RELAY_URL || 'wss://demo-relay.clasp.to'
const AUTH_URL = import.meta.env.VITE_AUTH_URL || 'https://demo-relay.clasp.to'

const client = shallowRef(null)
const connected = ref(false)
const sessionId = ref(null)
const userName = ref(localStorage.getItem('clasp_demo_name') || '')
const authToken = ref(localStorage.getItem('clasp_demo_token') || '')
const authMode = ref(localStorage.getItem('clasp_demo_auth') || '') // 'guest' | 'user'
const error = ref(null)
// Set when a registered user's token was refused: they have to sign in again.
const sessionExpired = ref(false)

let activeToken = null

async function authRequest(endpoint, body) {
  const res = await fetch(`${AUTH_URL}/auth/${endpoint}`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(body),
  })
  if (!res.ok) {
    const text = await res.text()
    throw new Error(text || `Auth ${endpoint} failed`)
  }
  return res.json()
}

function saveAuth(token, name, mode) {
  sessionExpired.value = false
  authToken.value = token
  userName.value = name
  authMode.value = mode
  localStorage.setItem('clasp_demo_token', token)
  localStorage.setItem('clasp_demo_name', name)
  localStorage.setItem('clasp_demo_auth', mode)
}

async function loginAsGuest(name) {
  const data = await authRequest('guest', { name })
  saveAuth(data.token, name, 'guest')
  sessionId.value = data.session_id || data.sessionId || null
  return data
}

async function register(username, password) {
  const data = await authRequest('register', { username, password })
  saveAuth(data.token, username, 'user')
  sessionId.value = data.session_id || data.sessionId || null
  return data
}

async function login(username, password) {
  const data = await authRequest('login', { username, password })
  saveAuth(data.token, username, 'user')
  sessionId.value = data.session_id || data.sessionId || null
  return data
}

function logout() {
  disconnect()
  authToken.value = ''
  sessionId.value = null
  userName.value = ''
  authMode.value = ''
  activeToken = null
  sessionExpired.value = false
  localStorage.removeItem('clasp_demo_token')
  localStorage.removeItem('clasp_demo_name')
  localStorage.removeItem('clasp_demo_auth')
}

function disconnect() {
  if (client.value) {
    try { client.value.close() } catch {}
    client.value = null
  }
  connected.value = false
  activeToken = null
}

// A guest reload after a refusal, so a relay that refuses even fresh guest
// tokens does not reload the page in a loop.
const GUEST_RELOAD_KEY = 'clasp_demo_refused_at'

/**
 * The relay refused this client's token (expired, revoked, or forgotten by
 * a restart). Stop the client, which would otherwise retry the same token.
 * A guest gets a fresh token by reloading the page; a registered user's
 * token is dropped and they are asked to sign in again.
 */
function onTokenRefused() {
  disconnect()
  if (authMode.value === 'user') {
    authToken.value = ''
    localStorage.removeItem('clasp_demo_token')
    sessionExpired.value = true
    error.value = 'Your session expired. Sign in again.'
    return
  }
  const last = Number(sessionStorage.getItem(GUEST_RELOAD_KEY) || 0)
  if (Date.now() - last < 30000) {
    error.value = 'The relay refused a new guest token.'
    return
  }
  sessionStorage.setItem(GUEST_RELOAD_KEY, String(Date.now()))
  window.location.reload()
}

/**
 * Ensure we have a valid auth token. Guest tokens are refreshed every time
 * to avoid the 10-second timeout when a stale token hits the relay.
 * Registered user tokens are reused (they can re-login if expired).
 */
async function ensureAuth(fallbackName) {
  // Registered users keep their token -- only guests need a fresh one
  if (authMode.value === 'user' && authToken.value) return
  // A user whose session expired signs in again; a demo page mounting
  // meanwhile must not quietly turn them into a guest.
  if (sessionExpired.value) throw new Error('Your session expired. Sign in again.')

  // Get a fresh guest token. Avoids stale CPSK tokens after relay restart.
  // If the name conflicts with a registered user (409), use a generic name.
  const name = userName.value || fallbackName || 'guest'
  try {
    await loginAsGuest(name)
  } catch {
    const guestName = 'guest-' + Date.now().toString(36).slice(-6)
    await loginAsGuest(guestName)
  }
}

/**
 * Connect to the relay. Reuses existing connection if the token hasn't changed.
 * Call ensureAuth() before this to guarantee a valid token.
 */
async function connect() {
  const token = authToken.value

  // Reuse existing live connection opened with same token
  if (client.value && activeToken === token) {
    return client.value
  }

  // Close stale connection
  if (client.value) {
    try { client.value.close() } catch {}
    client.value = null
    connected.value = false
  }

  // Built by hand rather than with ClaspBuilder.connect(), so a first
  // connect that fails still leaves a handle: core 4.3 keeps reconnecting
  // that client, and only its last ERROR says the token was refused (the
  // rejection itself reads "Connection closed before WELCOME").
  const { Clasp } = await import('@clasp-to/core')
  const options = { name: userName.value || 'demo-user', reconnect: true }
  if (token) options.token = token
  const c = new Clasp(RELAY_URL, options)
  try {
    await c.connect()
  } catch (e) {
    const refused = isRefusalError(e) || lastErrorRefused(c)
    try { c.close() } catch {}
    if (refused) onTokenRefused()
    throw e
  }

  client.value = c
  connected.value = true
  activeToken = token
  sessionId.value = c.session || null
  error.value = null

  c.onDisconnect(() => {
    if (client.value !== c) return
    connected.value = false
    if (lastErrorRefused(c)) onTokenRefused()
  })
  c.onError((e) => {
    if (client.value !== c) return
    error.value = e?.message || 'Connection error'
    if (isRefusalError(e)) onTokenRefused()
  })
  c.onReconnect(() => { connected.value = true; error.value = null })

  return c
}

export function useRelay() {
  return {
    client,
    connected: readonly(connected),
    sessionId: readonly(sessionId),
    userName,
    authToken: readonly(authToken),
    authMode: readonly(authMode),
    error: readonly(error),
    sessionExpired: readonly(sessionExpired),
    RELAY_URL,
    AUTH_URL,
    connect,
    disconnect,
    ensureAuth,
    loginAsGuest,
    register,
    login,
    logout,
  }
}
