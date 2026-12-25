import { ref, readonly, computed } from 'vue'
import type { Router } from '../lib/types'
import { useElectron } from './useElectron'
import { loadFromStorage, saveToStorage } from './useStorage'
import { isUp } from '../lib/choose-router'
import { useNotifications } from './useNotifications'
import { useRules } from './useRules'
import { useAppConfig } from './useAppConfig'
import { toRulesFile } from '../lib/rules-file'
import { joinProblem, plainError } from '../lib/plain-error'

const routers = ref<Router[]>([])
const editingRouter = ref<Router | null>(null)

// Persistence
function loadRouters(): Router[] {
  const saved = loadFromStorage<Partial<Router>[]>('routers', [])
  return saved.map(r => ({ ...r, status: 'disconnected' } as Router))
}

function saveRouters() {
  const toSave = routers.value.map(r => {
    // Rules and access are attached when the Studio starts, never stored here.
    const { status, error, rulesContent, appConfigContent, ...rest } = r
    return rest
  })
  saveToStorage('routers', toSave)
}

async function restore() {
  const saved = loadRouters()
  const { invoke } = useElectron()

  for (const config of saved) {
    try {
      const result = await invoke<{ id: string }>('startServer', startable(config))
      config.id = result?.id || config.id
      config.status = 'connected'
    } catch (err: any) {
      config.status = 'error'
      config.error = plainError(err.message)
    }
    routers.value.push(config)
  }
}

/**
 * What starts a router: a plain copy (IPC cannot clone Vue proxies), with
 * the rules and access settings it runs, as of now.
 */
function startable(r: Router): Router {
  const copy = JSON.parse(JSON.stringify(r)) as Router
  delete copy.rulesContent
  delete copy.appConfigContent
  if (!r.isRemote && r.useRules) copy.rulesContent = JSON.stringify(toRulesFile(useRules().rules.value as any), null, 2)
  if (!r.isRemote && r.useAppConfig) copy.appConfigContent = useAppConfig().fileContent()
  return copy
}

async function add(config: Partial<Router>) {
  const { notify } = useNotifications()
  const { invoke } = useElectron()
  const isEditing = editingRouter.value !== null

  const router: Router = {
    id: isEditing ? editingRouter.value!.id : Date.now().toString(),
    type: 'clasp',
    protocol: 'clasp',
    status: 'starting',
    name: config.name || `CLASP Router @ ${config.address || 'localhost:7330'}`,
    address: config.address || 'localhost:7330',
    announce: config.announce,
    authEnabled: config.authEnabled,
    token: config.token,
    tokenFileContent: config.tokenFileContent,
    ...config,
  } as Router

  try {
    // A running local router is left as it is by startServer: stop it, so
    // the edit takes effect. Its connections reconnect when it is back.
    if (isEditing && !router.isRemote) {
      await invoke('stopServer', router.id).catch(() => {})
      await new Promise((resolve) => setTimeout(resolve, 400))
    }
    const result = await invoke<{ id: string }>('startServer', startable(router))
    router.id = result?.id || router.id
    router.status = 'connected'

    if (isEditing) {
      const idx = routers.value.findIndex(r => r.id === router.id)
      if (idx !== -1) routers.value[idx] = router
      else routers.value.push(router)
    } else {
      routers.value.push(router)
    }
    editingRouter.value = null
    saveRouters()
    return true
  } catch (err: any) {
    router.status = 'error'
    router.error = router.isRemote ? joinProblem(plainError(err.message), !!router.token) : plainError(err.message)

    if (isEditing) {
      const idx = routers.value.findIndex(r => r.id === router.id)
      if (idx !== -1) routers.value[idx] = router
      else routers.value.push(router)
    } else {
      routers.value.push(router)
    }
    editingRouter.value = null
    saveRouters()
    notify(`${router.isRemote ? 'Could not join' : 'Could not start'} ${router.name}: ${router.error}`, 'error')
    return false
  }
}

async function remove(id: string) {
  const { invoke } = useElectron()
  try {
    await invoke('stopServer', id)
  } catch (err: any) {
    console.error('Failed to stop router:', err)
  }
  routers.value = routers.value.filter(r => r.id !== id)
  saveRouters()
}

async function restart(id: string) {
  const { invoke } = useElectron()
  const { notify } = useNotifications()
  const router = routers.value.find(r => r.id === id)
  if (!router) return

  router.status = 'reconnecting'
  router.error = undefined
  notify(`Restarting ${router.name}...`, 'info')

  try {
    await invoke('stopServer', id)
    await new Promise(resolve => setTimeout(resolve, 500))
    const result = await invoke<{ id: string }>('startServer', startable(router))
    router.id = result?.id || router.id
    router.status = 'connected'
    saveRouters()
    notify(`${router.name} restarted`, 'success')
  } catch (err: any) {
    router.status = 'error'
    router.error = plainError(err.message)
    saveRouters()
    notify(`Could not restart ${router.name}: ${router.error}`, 'error')
  }
}

function edit(id: string) {
  const router = routers.value.find(r => r.id === id)
  editingRouter.value = router || null
}

function cancelEdit() {
  editingRouter.value = null
}

async function addRemote(device: { id: string; name?: string; address?: string; host?: string; port?: number }) {
  const { notify } = useNotifications()
  editingRouter.value = null
  const address = device.address || device.host || ''
  const port = device.port || 7330
  const fullAddress = address.includes(':') ? address : `${address}:${port}`
  const wsAddress = /^wss?:\/\//.test(fullAddress) ? fullAddress : `ws://${fullAddress}`

  const existing = routers.value.find(r =>
    r.address === fullAddress || r.address === wsAddress || r.remoteAddress === fullAddress
  )
  if (existing) {
    notify(`Router "${existing.name}" already added`, 'warning')
    return
  }

  const name = device.name || `Remote Router @ ${fullAddress}`
  const ok = await add({
    id: `remote-${Date.now()}`,
    name,
    address: wsAddress,
    remoteAddress: fullAddress,
    isRemote: true,
    discoveredFrom: device.id,
  })
  if (ok) notify(`Added remote router: ${name}`, 'success')
}

/** The routers that can be used now. */
const availableRouters = computed(() => routers.value.filter(isUp))

function handleStatusUpdate(status: { id: string; status: string; error?: string }) {
  const router = routers.value.find(r => r.id === status.id)
  if (!router) return false
  router.status = status.status as any
  if (status.error) router.error = status.error
  else if (isUp(router)) router.error = undefined
  return true
}

export function useRouters() {
  return {
    routers: readonly(routers),
    editingRouter: readonly(editingRouter),
    availableRouters,
    restore,
    add,
    remove,
    restart,
    edit,
    cancelEdit,
    addRemote,
    saveRouters,
    handleStatusUpdate,
  }
}
