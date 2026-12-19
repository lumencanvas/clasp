import { ref, readonly, computed } from 'vue'
import type { SignalRoute, Signal } from '../lib/types'
import { loadFromStorage, saveToStorage } from './useStorage'
import { useConnections } from './useConnections'
import { useNotifications } from './useNotifications'
import { createRouteEngine } from '../lib/route-engine'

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

function showProblem(route: SignalRoute, message: string) {
  if (shown.get(route.id) === message) return
  shown.set(route.id, message)
  const { notify } = useNotifications()
  notify(`Signal route from ${route.source.protocol} to ${route.target.protocol}: ${message}`, 'error')
}

/** Run the routes a signal triggers: each one sets its target on the router. */
async function processSignal(signal: Signal): Promise<void> {
  const api = window.clasp
  if (!api?.routeSignal) return
  const { connections } = useConnections()
  const { outputs, problems } = engine.process(signal, routes.value, connections.value as any)
  for (const { route, message } of problems) showProblem(route, message)

  await Promise.all(outputs.map(async ({ route, protocol, address, value }) => {
    const result = await api.routeSignal({ sourceId: signal.bridgeId, protocol, address, value })
      .catch((e: any) => ({ success: false, error: e.message as string }))
    if (result.success) shown.delete(route.id)
    else showProblem(route, result.error ?? 'could not send')
  }))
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
  }
}
