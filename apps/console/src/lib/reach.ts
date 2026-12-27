// Where clients reach this relay, from the host's listeners: shared by the
// Connect page, day zero and the code the tap shows.
import { app } from './session'

export function listener(prefix: string) {
  return app.host?.listeners.find((l) => l.name.toLowerCase().startsWith(prefix))
}

export function portOf(address: string) {
  return Number(address.slice(address.lastIndexOf(':') + 1))
}

export function hostOf(address: string) {
  return address.slice(0, address.lastIndexOf(':')).replace(/^\[|\]$/g, '')
}

/** The WebSocket listener binds only to this machine. */
export function loopbackOnly(): boolean {
  const ws = listener('websocket')
  const h = ws ? hostOf(ws.address) : ''
  return h === '127.0.0.1' || h === '::1' || h === 'localhost'
}

/** Host names and addresses a client could use, best first. */
export function hosts(): string[] {
  const ws = listener('websocket')
  if (!ws) return []
  const bound = hostOf(ws.address)
  if (bound !== '0.0.0.0' && bound !== '::') return [bound]
  const reach = app.host?.reach
  const out: string[] = []
  // The name this page was opened by is known to reach this machine; the
  // machine's own addresses next; its .local name last, since it needs
  // mDNS on the network, which nothing here has checked.
  const page = location.hostname
  if (page && page !== 'localhost' && page !== '127.0.0.1' && page !== '[::1]') out.push(page)
  for (const a of reach?.addresses ?? []) out.push(a.includes(':') ? `[${a}]` : a)
  if (reach?.host_name) out.push(reach.host_name.includes('.') ? reach.host_name : `${reach.host_name}.local`)
  const unique = [...new Set(out)]
  return unique.length ? unique : ['127.0.0.1']
}

/** The WebSocket URL for `host` (the best one if none is given). */
export function wsUrl(host?: string): string {
  const ws = listener('websocket')
  const secure = ws?.name.includes('wss') ?? false
  return `${secure ? 'wss' : 'ws'}://${host || hosts()[0] || '127.0.0.1'}:${ws ? portOf(ws.address) : 7330}`
}
