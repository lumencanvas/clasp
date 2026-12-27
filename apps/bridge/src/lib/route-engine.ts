// Signal routes: which routes a signal triggers, and the address and value
// each one sets on the router. The router delivers that SET to the target
// protocol's connection.
import type { AnyProtocol, Connection, Signal, SignalEndpoint, SignalRoute } from './types'
import { applyTransform } from './transforms'
import { shapeValue } from './shape'
import { evaluate } from './expression'
import { matchPattern } from './pattern-cache'
import {
  dmxPlace, isUnder, midiPlace, namespaceOf, underNamespace, type MidiKind,
} from './signal-address'
import { isIndustrial } from './patch-model'

export type RouteConnection = Pick<Connection, 'type' | 'protocol'> &
  Partial<Pick<Connection, 'namespace' | 'universe' | 'universes' | 'subnet'>>

export interface RouteOutput {
  route: SignalRoute
  protocol: AnyProtocol
  address: string
  value: any
}

export interface RouteResult {
  outputs: RouteOutput[]
  /** Routes that matched but cannot send, and why. */
  problems: { route: SignalRoute; message: string }[]
}

const dmxLike = (protocol: AnyProtocol) => ['artnet', 'sacn', 'dmx'].includes(protocol)

/** A form number; a cleared field gives '' and means any. */
function given(n: unknown): n is number {
  return typeof n === 'number' && Number.isFinite(n)
}

function connectionsOf(protocol: AnyProtocol, connections: readonly RouteConnection[]) {
  return connections.filter((c) => (c.type || c.protocol) === protocol)
}

/** The namespaces `protocol` has here; its default when it has none. */
function namespacesOf(protocol: AnyProtocol, connections: readonly RouteConnection[]): string[] {
  const found = connectionsOf(protocol, connections).map((c) => namespaceOf(protocol, c.namespace))
  return found.length ? found : [namespaceOf(protocol)]
}

/**
 * Whether `signal` is one `source` selects. The protocol must be the
 * signal's own: the app sees a value twice, once from the connection that
 * received it and once from the router as `clasp`, and a route must run on
 * one of them.
 */
export function matchesSource(
  signal: Signal,
  source: SignalEndpoint,
  connections: readonly RouteConnection[] = []
): boolean {
  const address = signal.address
  if (!address || signal.protocol !== source.protocol) return false

  if (source.address) {
    const pattern = source.address
    const matches = matchPattern(pattern, address) ||
      // `/fader1` for `/osc/fader1`: the address as the protocol writes it.
      (source.protocol !== 'clasp' && namespacesOf(source.protocol, connections)
        .some((ns) => matchPattern(underNamespace(ns, pattern), address)))
    if (!matches) return false
  }
  if (source.protocol === 'midi') {
    const place = midiPlace(address, signal.value)
    if (source.midiType && place?.kind !== source.midiType) return false
    if (given(source.midiChannel) && place?.channel !== source.midiChannel) return false
    if (given(source.midiNumber) && place?.number !== source.midiNumber) return false
  }
  if (dmxLike(source.protocol)) {
    const place = dmxPlace(address)
    if (given(source.dmxUniverse) && place?.universe !== source.dmxUniverse) return false
    if (given(source.dmxChannel) && place?.channel !== source.dmxChannel) return false
  }
  return true
}

/** The universe a DMX style target uses when the route names none. */
function defaultUniverse(target: SignalEndpoint, connections: readonly RouteConnection[]): number {
  const c = connectionsOf(target.protocol, connections)[0]
  if (target.protocol === 'artnet') return ((c?.subnet ?? 0) << 4) | (c?.universe ?? 0)
  if (target.protocol === 'sacn') return c?.universes?.[0] ?? c?.universe ?? 1
  return c?.universe ?? 0
}

/** The signal's address without its source's namespace: `/fader1`. */
function localAddress(signal: Signal, connections: readonly RouteConnection[]): string {
  const address = signal.address as string
  if (!signal.protocol || signal.protocol === 'clasp') return address
  const ns = namespacesOf(signal.protocol, connections).find((n) => isUnder(n, address))
  return ns ? address.slice(ns.length) : address
}

function midiTarget(target: SignalEndpoint, signal: Signal) {
  const from = signal.protocol === 'midi' ? midiPlace(signal.address!, signal.value) : null
  const kind = (target.midiType || from?.kind || 'cc') as MidiKind
  return {
    kind,
    channel: given(target.midiChannel) ? target.midiChannel : from?.channel ?? 1,
    number: given(target.midiNumber) ? target.midiNumber : from?.number,
  }
}

/** The router address a route sets for `signal`, or why there is none. */
export function targetAddress(
  route: SignalRoute,
  signal: Signal,
  connections: readonly RouteConnection[]
): { address: string } | { error: string } {
  const { source, target } = route
  const namespaces = target.protocol === 'clasp' ? [''] : namespacesOf(target.protocol, connections)
  const place = (address: string) => {
    const path = address.startsWith('/') ? address : `/${address}`
    return namespaces.some((ns) => isUnder(ns, path)) ? path : underNamespace(namespaces[0], path)
  }
  // An industrial device is written only at an address under its own
  // namespace: a guess at which device of several would write a PLC
  // nobody meant to.
  const industrial = isIndustrial(target.protocol)

  if (target.address) {
    let address = target.address
    if (address.endsWith('/**')) {
      // `/osc/**` to `/resolume/**` keeps what the source's ** matched.
      const base = source.address?.endsWith('/**') ? source.address.slice(0, -3) : null
      const rest = base !== null && isUnder(base, signal.address!)
        ? signal.address!.slice(base.length)
        : localAddress(signal, connections)
      address = address.slice(0, -3) + rest
    }
    if (address.includes('*')) return { error: `Target address ${target.address} must not hold a wildcard` }
    if (industrial && !namespaces.some((ns) => isUnder(ns, address))) {
      return { error: `${address} is under no ${target.protocol} device's namespace` }
    }
    return { address: place(address) }
  }
  if (dmxLike(target.protocol)) {
    const from = source.protocol && dmxLike(source.protocol) ? dmxPlace(signal.address!) : null
    const universe = given(target.dmxUniverse)
      ? target.dmxUniverse
      : from?.universe ?? defaultUniverse(target, connections)
    const channel = given(target.dmxChannel) ? target.dmxChannel : from?.channel ?? 1
    return { address: `${namespaces[0]}/${universe}/${channel}` }
  }
  if (target.protocol === 'midi') {
    const { kind, channel, number } = midiTarget(target, signal)
    const base = `${namespaces[0]}/default/ch/${channel - 1}`
    if (kind === 'pitchbend') return { address: `${base}/bend` }
    if (kind === 'program') return { address: `${base}/program` }
    if (number === undefined) return { error: 'The MIDI target needs a note or controller number' }
    return { address: kind === 'cc' ? `${base}/cc/${number}` : `${base}/note` }
  }
  if (target.protocol === 'clasp') return { address: signal.address! }
  if (industrial) return { error: `A cable to a ${target.protocol} device needs one of its points` }
  return { address: place(localAddress(signal, connections)) }
}

function atJsonPath(value: any, path?: string): any {
  if (!path) return value
  let result = value
  for (const part of path.replace(/^\$\.?/, '').split(/\.|\[|\]/).filter(Boolean)) {
    if (result == null) return undefined
    result = result[part]
  }
  return result
}

function toNumber(value: any): number {
  if (typeof value === 'number') return value
  if (typeof value === 'boolean') return value ? 1 : 0
  // A MIDI note: its velocity, 0 when released.
  if (value && typeof value.velocity === 'number') return value.on === false ? 0 : value.velocity
  return 0
}

/** The value a route sets, or undefined when it has none to set. */
export function targetValue(route: SignalRoute, signal: Signal, address: string): any {
  const { source, target, transform } = route
  const raw = atJsonPath(signal.value, source.jsonPath)
  // Text, lists and notes pass through a direct route as they are.
  let value = route.shape
    ? shapeValue(route.shape, toNumber(raw), route.id, Date.now(), evaluate)
    : transform.type === 'direct' && typeof raw !== 'number'
      ? raw ?? null
      : applyTransform(toNumber(raw), transform)
  if (typeof value === 'number' && !Number.isFinite(value)) return undefined

  if (dmxLike(target.protocol)) {
    // A whole level 0 to 255: sACN reads a fraction as a part of full.
    return Math.min(255, Math.max(0, Math.round(toNumber(value))))
  }
  if (target.protocol === 'midi') {
    if (!address.endsWith('/note')) return Math.round(toNumber(value))
    if (typeof value?.note === 'number' && !given(target.midiNumber) && !target.midiType) return value
    const { kind, number } = midiTarget(target, signal)
    const velocity = Math.min(127, Math.max(0, Math.round(toNumber(value))))
    if (number === undefined) return undefined
    return { note: number, velocity, on: kind === 'noteon' && velocity > 0 }
  }
  return value
}

/**
 * Whether a route's output is one of its own source's signals. The router
 * shows every output as `clasp`; another protocol's source can see it only
 * at an address of that protocol.
 */
function feedsItself(
  route: SignalRoute, address: string, value: any, connections: readonly RouteConnection[]
): boolean {
  const { protocol } = route.source
  const reaches = protocol === 'clasp' ||
    namespacesOf(protocol, connections).some((ns) => isUnder(ns, address))
  return reaches && matchesSource({ protocol, address, value }, route.source, connections)
}

/** How long a route's own output may take to come back from the router. */
const RETURN_WINDOW_MS = 3000

export function createRouteEngine(now: () => number = Date.now) {
  // What routes have set, and the routes it came through: the router shows
  // it to the app again, and a route must not run on its own result.
  const returning = new Map<string, { value: string; through: Set<string>; at: number }[]>()

  function routesBehind(signal: Signal): Set<string> {
    if (signal.protocol !== 'clasp' || !signal.address) return new Set()
    const entries = (returning.get(signal.address) ?? []).filter((e) => now() - e.at < RETURN_WINDOW_MS)
    const i = entries.findIndex((e) => e.value === JSON.stringify(signal.value ?? null))
    const through = i >= 0 ? entries.splice(i, 1)[0].through : new Set<string>()
    if (entries.length) returning.set(signal.address, entries)
    else returning.delete(signal.address)
    return through
  }

  function remember(output: RouteOutput, through: Set<string>) {
    if (returning.size > 1024) {
      for (const [address, entries] of returning) {
        if (entries.every((e) => now() - e.at >= RETURN_WINDOW_MS)) returning.delete(address)
      }
    }
    const entries = returning.get(output.address) ?? []
    if (entries.length === 64) entries.shift()
    entries.push({ value: JSON.stringify(output.value), through, at: now() })
    returning.set(output.address, entries)
  }

  function process(
    signal: Signal,
    routes: readonly SignalRoute[],
    connections: readonly RouteConnection[]
  ): RouteResult {
    const result: RouteResult = { outputs: [], problems: [] }
    const behind = routesBehind(signal)

    for (const route of routes) {
      if (!route.enabled || behind.has(route.id)) continue
      if (!matchesSource(signal, route.source, connections)) continue

      const target = targetAddress(route, signal, connections)
      if ('error' in target) {
        result.problems.push({ route, message: target.error })
        continue
      }
      const value = targetValue(route, signal, target.address)
      if (value === undefined) continue
      if (feedsItself(route, target.address, value, connections)) {
        result.problems.push({
          route,
          message: `Its target ${target.address} is also its source, which would loop`,
        })
        continue
      }
      const output = { route, protocol: route.target.protocol, address: target.address, value }
      remember(output, new Set([...behind, route.id]))
      result.outputs.push(output)
    }
    return result
  }

  return { process }
}
