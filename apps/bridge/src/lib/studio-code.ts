// Join codes for a Studio run by the Bridge. The bundled router takes
// pre-shared keys only in its own format, which starts with this prefix;
// a code without it is refused as an unknown token kind.

export const CODE_PREFIX = 'cpsk_'

/** A new random code: 24 letters and digits after the prefix. */
export function studioCode(): string {
  const alphabet = 'ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789'
  const bytes = crypto.getRandomValues(new Uint8Array(24))
  let out = ''
  for (const b of bytes) out += alphabet[b % alphabet.length]
  return CODE_PREFIX + out
}

/** A code the user typed, as the router will accept it. */
export function asStudioCode(code: string): string {
  const c = code.trim()
  return c.startsWith(CODE_PREFIX) ? c : CODE_PREFIX + c
}

/**
 * The code a Studio asks for: its own, or, for a router saved before 5.1,
 * the first token of the token file it kept.
 */
export function savedCode(r: { authEnabled?: boolean; token?: string; tokenFileContent?: string } | undefined): string {
  if (!r || r.authEnabled === false) return r?.token ?? ''
  if (r.token) return r.token
  const line = String(r.tokenFileContent ?? '')
    .split('\n')
    .map((l) => l.trim())
    .find((l) => l && !l.startsWith('#'))
  return line ? line.split(/\s+/)[0]! : ''
}
