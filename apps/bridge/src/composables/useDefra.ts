// DefraDB: the node this Bridge uses, and snapshots of the setup kept in
// it (electron/ipc/defra.js). Peered nodes share their snapshots.
import { ref } from 'vue'
import type { DefraSnapshotInfo } from '../lib/types'
import { parsePatchFile } from '../lib/patch-file'
import { parseAccess } from '../lib/access-config'
import { readRules } from '../lib/rules-file'
import { loadFromStorage, saveToStorage } from './useStorage'
import { usePatchFile } from './usePatchFile'
import { useRules } from './useRules'
import { useAppConfig } from './useAppConfig'
import { useNotifications } from './useNotifications'

const url = ref(loadFromStorage<string>('defra-url', 'http://localhost:9181'))
const owner = ref(loadFromStorage<string>('defra-owner', ''))
const state = ref<'unknown' | 'checking' | 'ok' | 'down'>('unknown')
const problem = ref('')
const snapshots = ref<DefraSnapshotInfo[]>([])

function setUrl(next: string) {
  url.value = next.trim()
  saveToStorage('defra-url', url.value)
  state.value = 'unknown'
  snapshots.value = []
}

function setOwner(next: string) {
  owner.value = next
  saveToStorage('defra-owner', next)
}

/** Check the node and, when it answers, list the snapshots on it. */
async function check() {
  const api = window.clasp
  if (!api || !url.value) return
  state.value = 'checking'
  try {
    const s = await api.defraStatus(url.value)
    state.value = s.success && s.ok ? 'ok' : 'down'
    problem.value = s.ok ? '' : s.error || 'no answer'
  } catch (e: any) {
    state.value = 'down'
    problem.value = e?.message || 'no answer'
  }
  if (state.value === 'ok') await refresh()
}

async function refresh() {
  const r = await window.clasp?.defraListPatches(url.value)
  if (r?.success) snapshots.value = r.patches ?? []
  else if (r) problem.value = r.error || ''
}

async function save(name: string, note: string): Promise<boolean> {
  const api = window.clasp
  const { notify } = useNotifications()
  if (!api) return false
  const { currentPatch } = usePatchFile()
  const patch = await currentPatch()
  const r = await api.defraSavePatch(url.value, {
    patchId: `${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 8)}`,
    name: name.trim() || 'Snapshot',
    note: note.trim(),
    patch: JSON.stringify(patch),
    rules: JSON.stringify(useRules().rules.value),
    access: useAppConfig().fileContent(),
    owner: owner.value.trim(),
    createdAt: Math.floor(Date.now() / 1000),
  })
  if (!r.success) {
    notify(`The snapshot was not saved: ${r.error}`, 'error')
    return false
  }
  const { count } = usePatchFile()
  notify(`Saved "${name.trim() || 'Snapshot'}" to DefraDB: ${count(patch.devices.length, 'device')}, ${count(patch.cables.length, 'cable')}`, 'success')
  await refresh()
  return true
}

/** Put a snapshot's patch on the board, and its rules and access when asked. */
async function open(patchId: string, take: { rules: boolean; access: boolean }) {
  const api = window.clasp
  const { notify } = useNotifications()
  if (!api) return
  const r = await api.defraGetPatch(url.value, patchId)
  if (!r.success || !r.patch) {
    notify(`The snapshot did not open: ${r.error}`, 'error')
    return
  }
  const file = parsePatchFile(r.patch.patch)
  if ('error' in file) {
    notify(file.error, 'error')
    return
  }
  // Both are read before either is taken, so a snapshot whose access
  // settings cannot be read does not leave its rules half applied.
  try {
    const rules = take.rules ? readRules(JSON.parse(r.patch.rules || '[]')).rules : null
    const access = take.access ? parseAccess(JSON.parse(r.patch.access || '{}')).access : null
    if (rules) useRules().replaceAll(rules)
    if (access) useAppConfig().access.value = access
  } catch {
    notify('Its rules or access settings could not be read; the patch opens without them.', 'warning')
  }
  await usePatchFile().applyPatch(file, `"${r.patch.name}"`)
}

export function useDefra() {
  return { url, owner, state, problem, snapshots, setUrl, setOwner, check, refresh, save, open }
}
