// The relay's auth HTTP API (--auth-port): /auth/register, /auth/login,
// /auth/guest and /auth/logout.

/** Default HTTP request timeout in milliseconds. */
const DEFAULT_HTTP_TIMEOUT = 10_000

/** What /auth/register, /auth/login and /auth/guest answer. */
export interface AuthReply {
  id: string
  token: string
  username: string
  guestSecret?: string
  scopes?: string[]
}

/** POST to the auth server. `what` names the operation in errors. */
export async function authPost(
  url: string,
  what: string,
  body?: Record<string, unknown>,
  token?: string,
): Promise<Record<string, unknown>> {
  const controller = new AbortController()
  const timer = setTimeout(() => controller.abort(), DEFAULT_HTTP_TIMEOUT)
  let status: number, ok: boolean, text: string
  try {
    const res = await fetch(url, {
      method: 'POST',
      headers: {
        ...(body ? { 'Content-Type': 'application/json' } : {}),
        ...(token ? { Authorization: `Bearer ${token}` } : {}),
      },
      body: body ? JSON.stringify(body) : undefined,
      signal: controller.signal,
    })
    ;({ status, ok } = res)
    text = await res.text()
  } finally {
    clearTimeout(timer)
  }
  if (!ok) throw new Error(`${what} failed (${status}): ${text}`)
  try {
    return JSON.parse(text)
  } catch {
    throw new Error(`Expected JSON response from ${url}, got: ${text.slice(0, 200)}`)
  }
}

/** Read an auth answer, with the scopes the token was granted where they can be known. */
export function authReply(data: Record<string, unknown>): AuthReply {
  const token = data.token as string
  return {
    id: data.user_id as string,
    token,
    username: data.username as string,
    guestSecret: data.guest_secret as string | undefined,
    scopes: Array.isArray(data.scopes) ? (data.scopes as string[]) : tokenScopes(token),
  }
}

/**
 * The scopes a signed session token (`rtk_`) carries. Undefined for a `cpsk_`
 * token: it is opaque, and the relay does not report its scopes.
 */
export function tokenScopes(token: string): string[] | undefined {
  if (!token?.startsWith('rtk_')) return undefined
  try {
    const payload = token.slice(4).split('.')[0].replace(/-/g, '+').replace(/_/g, '/')
    const bytes = Uint8Array.from(atob(payload), (c) => c.charCodeAt(0))
    const { scopes } = JSON.parse(new TextDecoder().decode(bytes))
    return Array.isArray(scopes) ? scopes : undefined
  } catch {
    return undefined
  }
}
