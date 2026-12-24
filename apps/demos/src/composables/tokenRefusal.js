// A 5.0 relay ends a session whose token expired or was revoked (ERROR 302
// or 300) and refuses the token on the next connect. @clasp-to/core 4.3
// keeps retrying it; 4.4 stops and reports it. Either way the app has to
// notice and get a new token. These tell a refusal from other errors.

const REFUSED_CODES = new Set([300, 302])
const REFUSED_TEXT = /CLASP error 30[02]\b/

/** Whether an error reported by the client is a refused token. */
export function isRefusalError(error) {
  if (!error) return false
  if (REFUSED_CODES.has(error.code)) return true
  return REFUSED_TEXT.test(String(error.message || error))
}

/** Whether the last ERROR the server sent this client refused its token. */
export function lastErrorRefused(client) {
  const last = typeof client?.getLastError === 'function' ? client.getLastError() : null
  return Boolean(last && REFUSED_CODES.has(last.code))
}
