import { ref, readonly } from 'vue'
import type { Connection, Protocol } from '../lib/types'
import { useElectron } from './useElectron'
import { loadFromStorage, saveToStorage } from './useStorage'
import { useNotifications } from './useNotifications'
import { useRouters } from './useRouters'
import { chooseRouter, isUp } from '../lib/choose-router'

const connections = ref<Connection[]>([])
const editingConnection = ref<Connection | null>(null)

function loadConnections(): Connection[] {
  const saved = loadFromStorage<Partial<Connection>[]>('servers', [])
  return saved.map(s => ({ ...s, status: 'disconnected' } as Connection))
}

function saveConnections() {
  const toSave = connections.value.map(s => ({
    id: s.id, type: s.type, protocol: s.protocol, name: s.name,
    address: s.address, routerId: s.routerId,
    bind: s.bind, port: s.port, host: s.host, outputAddress: s.outputAddress, topics: s.topics,
    mode: s.mode, basePath: s.basePath, cors: s.cors, corsOrigins: s.corsOrigins, authToken: s.authToken,
    subnet: s.subnet, universe: s.universe, serialPort: s.serialPort,
    dmxInterface: s.dmxInterface, refreshRate: s.refreshRate,
    token: s.token, namespace: s.namespace,
    inputPort: s.inputPort, outputPort: s.outputPort,
    clientId: s.clientId, qos: s.qos, keepAlive: s.keepAlive,
    authEnabled: s.authEnabled, username: s.username, password: s.password,
    universes: s.universes, sourceName: s.sourceName, priority: s.priority,
    multicast: s.multicast, bindAddress: s.bindAddress,
    unicastDestinations: s.unicastDestinations,
    // Industrial: the points, writes, poll interval and the gateway's options.
    points: s.points, writes: s.writes, intervalMs: s.intervalMs, device: s.device,
  }))
  saveToStorage('servers', toSave)
}

/** Put a connection in the list, in place of one with its id. */
function put(connection: Connection): Connection {
  const idx = connections.value.findIndex(s => s.id === connection.id)
  if (idx !== -1) connections.value[idx] = connection
  else connections.value.push(connection)
  // The list's own copy, which the UI follows.
  return connections.value.find(s => s.id === connection.id)!
}

/**
 * Start `config` on the router it was given, and show it meanwhile: the main
 * process may report on it before it answers. Returns what went wrong.
 */
async function start(config: Connection): Promise<string | null> {
  const { invoke } = useElectron()
  const { routers } = useRouters()
  const live = put({ ...config, status: 'starting', error: undefined, routerConnected: undefined, routerError: undefined })
  const choice = chooseRouter(config.routerId, routers.value)
  try {
    if ('error' in choice) throw new Error(choice.error)
    live.routerId = choice.router.id
    // A plain copy: a form's lists (MQTT topics, sACN universes) are Vue
    // proxies, which IPC cannot clone.
    await invoke('startServer', JSON.parse(JSON.stringify({ ...config, routerId: choice.router.id })))
    live.status = 'connected'
    return null
  } catch (err: any) {
    live.status = 'error'
    live.error = err.message
    return err.message
  }
}

async function restore() {
  for (const config of loadConnections()) await start(config)
  saveConnections()
}

/** Add or, after edit(), replace a connection. False when it did not start. */
async function add(config: Partial<Connection>) {
  const { notify } = useNotifications()
  const { routers } = useRouters()

  const choice = chooseRouter(config.routerId, routers.value)
  if ('error' in choice) {
    notify(choice.error, 'error')
    return false
  }
  const error = await start({
    ...config,
    id: editingConnection.value?.id ?? config.id ?? Date.now().toString(),
    routerId: choice.router.id,
  } as Connection)
  editingConnection.value = null
  saveConnections()
  if (error) {
    notify(`Failed to start connection: ${error}`, 'error')
    return false
  }
  if (!isUp(choice.router)) {
    notify(`Router "${choice.router.name}" is not available. The connection uses it as soon as it is.`, 'warning')
  }
  return true
}

async function remove(id: string) {
  const { invoke } = useElectron()
  try {
    await invoke('stopServer', id)
  } catch (err) {
    console.error('Failed to stop connection:', err)
  }
  connections.value = connections.value.filter(s => s.id !== id)
  saveConnections()
}

async function restart(id: string) {
  const { invoke } = useElectron()
  const { notify } = useNotifications()
  const conn = connections.value.find(s => s.id === id)
  if (!conn) return

  notify(`Restarting ${conn.name}...`, 'info')
  await invoke('stopServer', id).catch(() => {})
  const error = await start(JSON.parse(JSON.stringify(conn)))
  saveConnections()
  if (error) notify(`Failed to restart ${conn.name}: ${error}`, 'error')
  else notify(`${conn.name} restarted successfully`, 'success')
}

function edit(id: string) {
  editingConnection.value = connections.value.find(s => s.id === id) || null
}

function cancelEdit() {
  editingConnection.value = null
}

function handleStatusUpdate(status: { id: string; status: string; error?: string }): boolean {
  const conn = connections.value.find(s => s.id === status.id)
  if (!conn) return false
  conn.status = status.status as any
  if (status.error) conn.error = status.error
  return true
}

/** What a running bridge reports: lost its broker or server, back again. */
function handleBridgeEvent(e: { bridgeId: string; event: string; data?: string | null }) {
  const conn = connections.value.find((s) => s.id === e.bridgeId)
  if (!conn) return
  if (e.event === 'error') {
    conn.status = 'error'
    conn.error = e.data || 'Error'
  } else if (e.event === 'disconnected') {
    conn.status = 'reconnecting'
    conn.error = e.data || undefined
  } else if (e.event === 'connected') {
    conn.status = 'connected'
    conn.error = undefined
  }
}

function handleRouterStatus(status: { bridgeId: string; connected: boolean; error?: string; routerId?: string }) {
  const conn = connections.value.find(s => s.id === status.bridgeId)
  if (conn) {
    conn.routerConnected = status.connected
    conn.routerError = status.error || undefined
    conn.connectedRouterId = status.routerId || undefined
  }
}

export function useConnections() {
  return {
    connections: readonly(connections),
    editingConnection: readonly(editingConnection),
    restore,
    add,
    remove,
    restart,
    edit,
    cancelEdit,
    saveConnections,
    handleStatusUpdate,
    handleRouterStatus,
    handleBridgeEvent,
  }
}
