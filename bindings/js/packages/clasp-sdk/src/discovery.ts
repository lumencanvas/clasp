import type { DiscoveredRouter, DiscoveryEvent } from './types'

/** Default discovery timeout in milliseconds. */
const DEFAULT_DISCOVERY_TIMEOUT = 3000

/** Default poll interval in milliseconds. */
const DEFAULT_POLL_INTERVAL = 5000

/** Options for discovery through a rendezvous server. */
export interface RendezvousOptions {
  /** Discovery timeout in milliseconds (default: 3000). */
  timeout?: number
  /** Rendezvous server base URL, such as `http://relay.example.com:7340`. */
  rendezvousUrl?: string
  /** Only devices registered with this tag. */
  tag?: string
  /** Bearer token, needed when the rendezvous server is on a relay with auth. */
  token?: string
}

/**
 * Discover CLASP routers.
 *
 * With `rendezvousUrl`, asks that rendezvous server for its registered
 * devices. Without it, probes routers on this machine (see `discoverLocal`).
 */
export async function discover(options: RendezvousOptions = {}): Promise<DiscoveredRouter[]> {
  const { timeout = DEFAULT_DISCOVERY_TIMEOUT, rendezvousUrl, tag, token } = options

  if (rendezvousUrl) {
    const controller = new AbortController()
    const timer = setTimeout(() => controller.abort(), timeout)
    try {
      const base = rendezvousUrl.replace(/\/+$/, '')
      const query = tag ? `?tag=${encodeURIComponent(tag)}` : ''
      const headers: Record<string, string> = {}
      if (token) headers.Authorization = `Bearer ${token}`
      const res = await fetch(`${base}/api/v1/discover${query}`, {
        headers,
        signal: controller.signal,
      })
      if (!res.ok) return []
      const data = await res.json()
      const devices = Array.isArray(data) ? data : data.devices || []
      return devices
        .map((d: Record<string, unknown>) => ({
          name: (d.name as string) || 'Unknown',
          url: deviceUrl(d),
        }))
        .filter((r: DiscoveredRouter) => r.url !== '')
    } catch {
      return []
    } finally {
      clearTimeout(timer)
    }
  }

  return discoverLocal({ timeout })
}

/**
 * The WebSocket URL of a registered device: its `wss` endpoint, else its
 * `ws` endpoint, else a plain `url` field.
 */
function deviceUrl(d: Record<string, unknown>): string {
  const endpoints = d.endpoints
  if (endpoints && typeof endpoints === 'object' && !Array.isArray(endpoints)) {
    const map = endpoints as Record<string, unknown>
    for (const key of ['wss', 'ws']) {
      if (typeof map[key] === 'string') return map[key] as string
    }
  }
  return typeof d.url === 'string' ? d.url : ''
}

/**
 * Discover CLASP routers on localhost and common LAN ports.
 * Probes ports 7330-7339 on localhost.
 */
export async function discoverLocal(options: {
  timeout?: number
} = {}): Promise<DiscoveredRouter[]> {
  const { timeout = DEFAULT_DISCOVERY_TIMEOUT } = options

  const candidates: string[] = []
  for (let port = 7330; port <= 7339; port++) {
    candidates.push(`ws://localhost:${port}`)
    candidates.push(`ws://127.0.0.1:${port}`)
  }

  const results: DiscoveredRouter[] = []
  const seen = new Set<string>()

  const checks = candidates.map(async (url) => {
    try {
      const wsPort = parseInt(new URL(url).port, 10)
      const authPort = wsPort + 20
      const hostname = new URL(url).hostname
      const httpUrl = `http://${hostname}:${authPort}`
      const controller = new AbortController()
      const timer = setTimeout(() => controller.abort(), timeout)
      const res = await fetch(`${httpUrl}/auth/guest`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: '{}',
        signal: controller.signal,
      })
      clearTimeout(timer)
      if (res.ok || res.status === 401 || res.status === 403) {
        // Deduplicate localhost and 127.0.0.1
        const key = `${wsPort}`
        if (!seen.has(key)) {
          seen.add(key)
          results.push({ name: 'Local Router', url: `ws://localhost:${wsPort}` })
        }
      }
    } catch {
      // Not reachable
    }
  })

  await Promise.all(checks)
  return results
}

/**
 * Watch for routers appearing and disappearing on the network.
 * Polls the rendezvous server at the given interval.
 *
 * @returns A stop function to cancel watching.
 */
export function watch(
  callback: (event: DiscoveryEvent) => void,
  options: RendezvousOptions & { rendezvousUrl: string; interval?: number } = { rendezvousUrl: '' }
): () => void {
  const { rendezvousUrl, interval = DEFAULT_POLL_INTERVAL, timeout, tag, token } = options
  const known = new Map<string, DiscoveredRouter>()
  let stopped = false

  const poll = async () => {
    if (stopped) return
    try {
      const routers = await discover({ rendezvousUrl, timeout, tag, token })
      const currentUrls = new Set<string>()

      for (const router of routers) {
        currentUrls.add(router.url)
        if (!known.has(router.url)) {
          known.set(router.url, router)
          callback({ type: 'found', name: router.name, url: router.url })
        }
      }

      for (const [url, router] of known) {
        if (!currentUrls.has(url)) {
          known.delete(url)
          callback({ type: 'lost', name: router.name })
        }
      }
    } catch (err) {
      callback({ type: 'error', name: '', error: err instanceof Error ? err : new Error(String(err)) })
    }
  }

  // Initial poll
  poll()
  const timer = setInterval(poll, interval)

  return () => {
    stopped = true
    clearInterval(timer)
  }
}
