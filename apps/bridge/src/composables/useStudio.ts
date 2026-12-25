// The Studio: the router every device of this Bridge goes through. The
// first router is it; on a first run the app starts one on this computer,
// reachable from this computer only, so nobody types a URL to begin.

import { computed, ref } from 'vue'
import type { Connection, Router } from '../lib/types'
import { accessProblems } from '../lib/access-config'
import { useRouters } from './useRouters'
import { useAppConfig } from './useAppConfig'
import { useNotifications } from './useNotifications'
import { useConnections } from './useConnections'
import { loadFromStorage, saveToStorage } from './useStorage'

const studioId = ref<string | null>(loadFromStorage<string | null>('studio', null))

const studio = computed<Router | null>(() => {
  const { routers } = useRouters()
  const list = routers.value as Router[]
  return list.find((r) => r.id === studioId.value) ?? list.find((r) => !r.isRemote) ?? list[0] ?? null
})

/**
 * Make `routerId` the Studio and move every device onto it; each one
 * restarts against the new router.
 */
async function moveTo(routerId: string) {
  studioId.value = routerId
  saveToStorage('studio', routerId)
  const { connections, edit, add } = useConnections()
  for (const c of (connections.value as Connection[]).slice()) {
    if (c.routerId === routerId) continue
    edit(c.id)
    await add({ ...JSON.parse(JSON.stringify(c)), routerId })
  }
}

const studioState = computed(() => {
  const r = studio.value
  if (!r) return { cls: 'bad', text: 'No Studio' }
  if (r.status === 'error') return { cls: 'bad', text: r.error || 'Not running' }
  if (r.status === 'starting' || r.status === 'reconnecting') return { cls: 'busy', text: 'Starting' }
  if (r.status === 'connected' || r.status === 'running') return { cls: 'live', text: r.isRemote ? 'Joined' : 'Running' }
  return { cls: '', text: 'Stopped' }
})

/** The address apps on this computer use to reach the Studio. */
const studioUrl = computed(() => {
  const r = studio.value
  if (!r) return ''
  const address = r.isRemote ? r.remoteAddress || r.address : r.address
  if (/^wss?:\/\//.test(address)) return address
  return `ws://${address.replace(/^0\.0\.0\.0/, 'localhost')}`
})

/** On a first run: a Studio on this computer. Returns whether it made one. */
async function ensureStudio(): Promise<boolean> {
  const { routers, add } = useRouters()
  if (routers.value.length) return false
  if (loadFromStorage<boolean>('studio-made', false)) return false
  saveToStorage('studio-made', true)
  await add({ name: 'My Studio', address: 'localhost:7330' })
  return true
}

/**
 * Change settings of the Studio run here and restart it with them. False
 * when there is none here (a joined Studio is configured where it runs).
 */
async function reconfigure(patch: Partial<Router>): Promise<boolean> {
  const r = studio.value
  if (!r || r.isRemote) return false
  // The relay refuses to start on access settings it cannot read: say what
  // to fix here instead of stopping the Studio.
  if (patch.useAppConfig ?? r.useAppConfig) {
    const problems = accessProblems(useAppConfig().access.value)
    if (problems.length) {
      useNotifications().notify(`Fix the Access page first: ${problems[0]}`, 'error')
      return false
    }
  }
  const { edit, add } = useRouters()
  edit(r.id)
  return add({ ...JSON.parse(JSON.stringify(r)), ...patch, id: r.id, error: undefined })
}

export function useStudio() {
  return { studio, studioState, studioUrl, ensureStudio, moveTo, reconfigure }
}
