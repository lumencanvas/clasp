// What each industrial device's gateway says about itself: its state at
// `<namespace>/_status`, and why a point is not read at
// `<namespace>/_quality/<point>`. Kept by connection id from the signals
// the bridge service forwards; nothing here is stored.

import { shallowRef } from 'vue'
import type { Connection, Signal } from '../lib/types'
import { isIndustrial } from '../lib/patch-model'
import { namespaceOf } from '../lib/signal-address'
import { readStatus, type GatewayStatus } from '../lib/industrial'
import { useConnections } from './useConnections'

const statuses = shallowRef(new Map<string, GatewayStatus>())
const qualities = shallowRef(new Map<string, Map<string, string>>())

function onSignal(signal: Signal) {
  const id = signal.bridgeId
  const address = signal.address
  if (!id || typeof address !== 'string' || !address.includes('/_')) return
  const c = (useConnections().connections.value as Connection[]).find((x) => x.id === id)
  if (!c || !isIndustrial(c.protocol || c.type)) return
  const ns = namespaceOf((c.protocol || c.type) as any, c.namespace)
  if (address === `${ns}/_status`) {
    const s = readStatus(signal.value)
    if (!s) return
    statuses.value = new Map(statuses.value).set(id, s)
  } else if (address.startsWith(`${ns}/_quality/`)) {
    const point = address.slice(`${ns}/_quality/`.length)
    const next = new Map(qualities.value)
    const of = new Map(next.get(id) ?? [])
    if (typeof signal.value === 'string' && signal.value) of.set(point, signal.value)
    else of.delete(point)
    qualities.value = next.set(id, of)
  }
}

/** Forget a device's state: it was stopped, changed or removed. */
function forget(id: string) {
  if (statuses.value.has(id)) {
    const next = new Map(statuses.value)
    next.delete(id)
    statuses.value = next
  }
  if (qualities.value.has(id)) {
    const next = new Map(qualities.value)
    next.delete(id)
    qualities.value = next
  }
}

export function useGateways() {
  return {
    onSignal,
    forget,
    statusOf: (id: string) => statuses.value.get(id),
    qualityOf: (id: string, point: string) => qualities.value.get(id)?.get(point),
  }
}
