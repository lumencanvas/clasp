// Which router a connection uses. It is always one the user can see: the
// one chosen, or the only one there is. Never a guess among several.
import type { Router } from './types'

type Choice = { router: Pick<Router, 'id' | 'name' | 'status'> } | { error: string }

export function chooseRouter(
  routerId: string | undefined,
  routers: readonly Pick<Router, 'id' | 'name' | 'status'>[]
): Choice {
  if (routerId) {
    const router = routers.find((r) => r.id === routerId)
    return router ? { router } : { error: 'Its router was removed. Edit the connection and choose another.' }
  }
  if (routers.length === 0) return { error: 'There is no CLASP router. Add a router first.' }
  if (routers.length > 1) return { error: 'Choose the router this connection uses.' }
  return { router: routers[0] }
}

export function isUp(router: Pick<Router, 'status'>): boolean {
  return router.status === 'connected' || router.status === 'running'
}
