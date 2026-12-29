import { ref, readonly, computed } from 'vue'
import type { AnyProtocol, SignalRoute, Signal } from '../lib/types'
import { loadFromStorage, saveToStorage } from './useStorage'
import { useConnections } from './useConnections'
import { useNotifications } from './useNotifications'
import { useRouters } from './useRouters'
import { useStudio } from './useStudio'
import { createRouteEngine } from '../lib/route-engine'
import { toSend } from '../lib/industrial'
import { isIndustrial } from '../lib/patch-model'
import { namespaceOf } from '../lib/signal-address'
import { settled } from '../lib/shape'
import { evaluate } from '../lib/expression'

const routes = ref<SignalRoute[]>([])
const editingRoute = ref<string | null>(null)

function saveRoutes() {
  saveToStorage('mappings', routes.value)
}

function load() {
  routes.value = loadFromStorage<SignalRoute[]>('mappings', [])
}

function add(route: SignalRoute) {
  if (editingRoute.value) {
    const idx = routes.value.findIndex(r => r.id === editingRoute.value)
    if (idx >= 0) routes.value[idx] = route
  } else {
    routes.value.push(route)
  }
  editingRoute.value = null
  saveRoutes()
}

function remove(id: string) {
  routes.value = routes.value.filter(r => r.id !== id)
  saveRoutes()
}

function edit(id: string) {
  editingRoute.value = id
}

function cancelEdit() {
  editingRoute.value = null
}

function toggle(id: string) {
  const route = routes.value.find(r => r.id === id)
  if (route) {
    route.enabled = !route.enabled
    saveRoutes()
  }
}

const engine = createRouteEngine()
// The last problem shown for each route, so a fader does not repeat it.
const shown = new Map<string, string>()

// One toast per problem, however many routes hit it: a Studio restart
// fails every cable at once, and they all say the same thing.
const lastToast = new Map<string, number>()

// A problem shows only when it lasts: devices restarting (the Studio, a
// window reload) fail cables for a moment, then send again.
const GRACE_MS = 3000
const grace = new Map<string, ReturnType<typeof setTimeout>>()

function showProblem(route: SignalRoute, message: string) {
  if (shown.get(route.id) === message) return
  shown.set(route.id, message)
  clearTimeout(grace.get(route.id))
  grace.set(route.id, setTimeout(() => {
    grace.delete(route.id)
    // Sent since, or failing some other way now: nothing to say.
    if (shown.get(route.id) !== message) return
    const now = Date.now()
    if (now - (lastToast.get(message) ?? 0) < 10_000) return
    lastToast.set(message, now)
    const what = route.jacks
      ? 'A cable could not send'
      : `A route from ${route.source.protocol} to ${route.target.protocol} could not send`
    useNotifications().notify(`${what}: ${message}`, 'error')
  }, GRACE_MS))
}

type Output = { route: SignalRoute; protocol: AnyProtocol; address: string; value: any }
const outputListeners = new Set<(outputs: Output[]) => void>()

/** Hear every value routes send: the patchbay's readouts and cable pulses. */
function onOutputs(listener: (outputs: Output[]) => void): () => void {
  outputListeners.add(listener)
  return () => outputListeners.delete(listener)
}

async function send(output: Output, sourceId?: string) {
  const api = window.clasp
  if (!api?.routeSignal) return
  const { route, protocol, address, value } = output
  const result = await api.routeSignal({ sourceId, protocol, address, value })
    .catch((e: any) => ({ success: false, error: e.message as string }))
  if (result.success) shown.delete(route.id)
  else showProblem(route, result.error ?? 'could not send')
}

// A rate capped cable sends at most maxRate a second; the newest value
// waits for its turn, so the last one always lands.
const lastSent = new Map<string, number>()
const waiting = new Map<string, { output: Output; sourceId?: string; timer: ReturnType<typeof setTimeout> }>()

function deliver(output: Output, sourceId?: string) {
  const rate = output.route.shape?.maxRate ?? 0
  if (!(rate > 0)) return void send(output, sourceId)
  const key = output.route.id
  const gap = 1000 / rate
  const since = Date.now() - (lastSent.get(key) ?? 0)
  const pending = waiting.get(key)
  if (since >= gap && !pending) {
    lastSent.set(key, Date.now())
    return void send(output, sourceId)
  }
  if (pending) {
    pending.output = output
    pending.sourceId = sourceId
    return
  }
  const timer = setTimeout(() => {
    const w = waiting.get(key)
    waiting.delete(key)
    if (!w) return
    lastSent.set(key, Date.now())
    send(w.output, w.sourceId)
  }, gap - since)
  waiting.set(key, { output, sourceId, timer })
}

// A smoothed cable keeps gliding after its source stops: run it again on
// the last signal until it settles.
const gliding = new Map<string, ReturnType<typeof setTimeout>>()

function glide(route: SignalRoute, signal: Signal) {
  const old = gliding.get(route.id)
  if (old) clearTimeout(old)
  gliding.set(route.id, setTimeout(() => {
    gliding.delete(route.id)
    const live = routes.value.find((r) => r.id === route.id)
    if (!live?.enabled || !live.shape) return
    run(signal, [live])
  }, 33))
}

/**
 * Which router a route's output goes through: the one its signal came
 * from, or the Studio for signals made in the app (the test signals).
 */
function via(signal: Signal): string | undefined {
  const id = signal.bridgeId
  const { connections } = useConnections()
  const { routers } = useRouters()
  if (id && (connections.value.some((c) => c.id === id) || routers.value.some((r) => r.id === id))) return id
  return useStudio().studio.value?.id ?? id
}

function run(signal: Signal, list: readonly SignalRoute[]) {
  const { connections } = useConnections()
  const processed = engine.process(signal, list, connections.value as any)
  for (const { route, message } of processed.problems) showProblem(route, message)
  const industrial = signal.held
    ? (connections.value as any[])
        .filter((c) => isIndustrial(c.protocol || c.type))
        .map((c) => namespaceOf((c.protocol || c.type) as any, c.namespace))
    : []
  const outputs = toSend(signal, processed.outputs, industrial)
  if (!outputs.length) return
  for (const listener of outputListeners) listener(outputs)
  for (const output of outputs) {
    deliver(output, via(signal))
    const shape = output.route.shape
    if (shape && shape.smooth > 0 && !settled(shape, toNumber(signal.value), output.route.id, evaluate)) {
      glide(output.route, signal)
    }
  }
}

/** Run the routes a signal triggers: each one sets its target on the router. */
async function processSignal(signal: Signal): Promise<void> {
  run(signal, routes.value)
}

function toNumber(value: any): number {
  if (typeof value === 'number') return value
  if (typeof value === 'boolean') return value ? 1 : 0
  if (value && typeof value.velocity === 'number') return value.on === false ? 0 : value.velocity
  return 0
}

/** Put back a whole set of routes: undo, redo and opening a patch file. */
function replaceAll(next: SignalRoute[]) {
  routes.value = next
  saveRoutes()
}

/** Change one route in place and save soon: shaping sliders move a lot. */
let saveTimer: ReturnType<typeof setTimeout> | null = null
function update(id: string, change: (route: SignalRoute) => void) {
  const route = routes.value.find((r) => r.id === id)
  if (!route) return
  change(route)
  if (saveTimer) clearTimeout(saveTimer)
  saveTimer = setTimeout(() => { saveTimer = null; saveRoutes() }, 300)
}

const routeCount = computed(() => routes.value.length)

export function useRoutes() {
  return {
    routes: readonly(routes),
    editingRoute: readonly(editingRoute),
    routeCount,
    load,
    add,
    remove,
    edit,
    cancelEdit,
    toggle,
    processSignal,
    saveRoutes,
    onOutputs,
    replaceAll,
    update,
  }
}
