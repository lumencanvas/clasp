// Access settings (the relay's app config), edited on the Access page and
// run by the Studio when it is told to. Saved as they change.
import { ref, watch } from 'vue'
import {
  emptyAccess, hasAccessRules, migrateAccess, parseAccess, toAppConfigFile, type AccessConfig,
} from '../lib/access-config'
import { loadFromStorage, saveToStorage } from './useStorage'
import { useElectron } from './useElectron'
import { useNotifications } from './useNotifications'

function load(): AccessConfig {
  const saved = loadFromStorage<AccessConfig | null>('access', null)
  if (saved) return parseAccess(saved).access
  // Before 5.1 the Access page kept a shape of its own under `appConfig`.
  const old = loadFromStorage<unknown>('appConfig', null)
  return old ? migrateAccess(old).access : emptyAccess()
}

const access = ref<AccessConfig>(load())
watch(access, (a) => saveToStorage('access', a), { deep: true })

/** The app config file for the relay, as text. */
function fileContent(): string {
  return JSON.stringify(toAppConfigFile(access.value), null, 2)
}

async function saveFile(): Promise<void> {
  const { invoke } = useElectron()
  const { notify } = useNotifications()
  const result = await invoke<{ canceled: boolean; filePath?: string }>('showSaveDialog', {
    title: 'Save the access settings',
    defaultPath: 'app-config.json',
    filters: [{ name: 'JSON', extensions: ['json'] }],
  })
  if (result?.canceled || !result?.filePath) return
  try {
    await invoke('writeFile', result.filePath, fileContent())
    notify(`Saved ${result.filePath}: give it to a relay with --app-config`, 'success')
  } catch (e: any) {
    notify(`Could not save: ${e.message}`, 'error')
  }
}

async function openFile(): Promise<void> {
  const { invoke } = useElectron()
  const { notify } = useNotifications()
  const result = await invoke<{ canceled: boolean; filePaths?: string[] }>('showOpenDialog', {
    title: 'Open an app config',
    filters: [{ name: 'JSON', extensions: ['json'] }],
    properties: ['openFile'],
  })
  const file = result?.filePaths?.[0]
  if (result?.canceled || !file) return
  try {
    const read = await invoke<{ success: boolean; content?: string; error?: string }>('readFile', file)
    if (!read?.success) throw new Error(read?.error || 'it could not be read')
    const { access: next, dropped } = parseAccess(JSON.parse(String(read.content)))
    access.value = next
    notify(
      `Opened ${file}` + (dropped ? `; ${dropped} check${dropped === 1 ? '' : 's'} this relay does not know were left out` : ''),
      dropped ? 'warning' : 'success'
    )
  } catch (e: any) {
    notify(`That is not an app config: ${e.message}`, 'error')
  }
}

function clear() {
  access.value = emptyAccess()
}

export function useAppConfig() {
  return { access, fileContent, saveFile, openFile, clear, hasRules: () => hasAccessRules(access.value) }
}
