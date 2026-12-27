// What the error codes a relay answers clients with mean, in plain words.
// The CLASP codes are in crates/clasp-core/src/error.rs; the router also
// sends a few HTTP-style ones (403, 404, 410, 429, 503).

const MEANINGS: Record<number, string> = {
  100: 'The frame could not be read',
  101: 'The message was not valid, or HELLO came twice',
  102: 'Protocol version not supported',
  200: 'Not a valid address',
  201: 'Nothing at that address',
  202: 'Not a valid pattern',
  300: 'No token, or one the relay does not know',
  301: 'Its token does not allow that',
  302: 'Its token has expired',
  400: 'Written over by someone else first, or a bad request',
  401: 'Locked by another client',
  402: 'The value was not accepted',
  403: 'Its token does not cover that namespace',
  404: 'Not found',
  410: 'Asked to replay from a point no longer kept',
  429: 'Over its rate limit',
  500: 'Something failed in the relay',
  501: 'Not turned on in this relay',
  502: 'Timed out',
  503: 'The relay was busy, or could not check the token',
}

export function meaning(code: number): string {
  return MEANINGS[code] ?? 'Other'
}
