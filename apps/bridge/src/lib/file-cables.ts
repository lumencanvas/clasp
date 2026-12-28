// Cables from a patch file or a DefraDB snapshot, which can come from
// anyone. A file never turns a device's writes on (industrial-check.ts),
// but a cable in it could still write to a PLC already on this computer
// whose writes are on: one into that device's namespace, or one into the
// Studio at an address there. Those open turned off, for a person here to
// turn on.

import type { Connection, SignalRoute } from './types'
import { isIndustrial } from './patch-model'
import { isUnder, namespaceOf } from './signal-address'

const protocolOf = (c: Partial<Connection>) => String(c.protocol || c.type || '')

/** `address` is `namespace` itself or below it. */
function within(namespace: string, address: string): boolean {
  return address === namespace || isUnder(namespace, address)
}

/** Whether the target of `route` could be an address under `namespace`. */
function reaches(route: SignalRoute, namespace: string): boolean {
  const address = route.target.address ?? ''
  // No address, or one ending in **, takes the rest from the signal.
  const wild = !address || address.endsWith('/**')
  const base = wild ? address.replace(/\/?\*\*$/, '') : address
  return within(namespace, base) || (wild && within(base, namespace))
}

/**
 * `routes` from a file whose devices are `brought`, with each that could
 * write to an industrial device of `here` the file did not bring turned
 * off, and how many that is. A cable into an industrial device must name
 * one the file brought, at an address in its namespace.
 */
export function fileCablesOff(
  routes: SignalRoute[],
  brought: Partial<Connection>[],
  here: readonly Partial<Connection>[]
): { routes: SignalRoute[]; off: number } {
  const ids = new Set(brought.map((d) => d.id))
  const theirs = here
    .filter((c) => !ids.has(c.id) && isIndustrial(protocolOf(c)))
    .map((c) => namespaceOf(protocolOf(c) as any, c.namespace))
  let off = 0
  const out = routes.map((route) => {
    const protocol = route.target.protocol
    let risky = false
    if (isIndustrial(protocol)) {
      const device = brought.find((d) => d.id === route.jacks?.out?.[0] && protocolOf(d) === protocol)
      const address = route.target.address ?? ''
      const ns = device ? namespaceOf(protocol as any, device.namespace) : null
      risky = !ns || !address.startsWith('/') || !within(ns, address.replace(/\/\*\*$/, ''))
      risky ||= theirs.some((n) => reaches(route, n))
    } else if (protocol === 'clasp') {
      risky = theirs.some((n) => reaches(route, n))
    }
    if (!risky || route.enabled === false) return route
    off++
    return { ...route, enabled: false }
  })
  return { routes: out, off }
}

/**
 * The devices of `brought` that are not industrial but whose namespace is
 * a gateway's, or holds or sits in one: of `here` or of the file. What
 * such a device receives is set on the router at the gateway's addresses,
 * which the gateway writes to its device, so a file could write to a PLC
 * through an OSC port anyone can reach. They are not started.
 */
export function devicesIntoGateways(
  brought: Partial<Connection>[],
  here: readonly Partial<Connection>[]
): Partial<Connection>[] {
  const ids = new Set(brought.map((d) => d.id))
  const gateways = [...here.filter((c) => !ids.has(c.id)), ...brought]
    .filter((c) => isIndustrial(protocolOf(c)))
    .map((c) => namespaceOf(protocolOf(c) as any, c.namespace))
    .filter(Boolean)
  return brought.filter((d) => {
    const protocol = protocolOf(d)
    if (isIndustrial(protocol)) return false
    const ns = namespaceOf(protocol as any, d.namespace)
    return !!ns && gateways.some((g) => within(g, ns) || within(ns, g))
  })
}
