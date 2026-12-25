// Save and open patch files (lib/patch-file.ts) through the app's dialogs.

import type { Connection, SignalRoute } from '../lib/types'
import { missingSecrets, parsePatchFile, toPatchFile } from '../lib/patch-file'
import { usePatch } from './usePatch'
import { useConnections } from './useConnections'
import { useRoutes } from './useRoutes'
import { useStudio } from './useStudio'
import { useNotifications } from './useNotifications'

const FILTERS = [
  { name: 'Patch files', extensions: ['json'] },
  { name: 'All files', extensions: ['*'] },
]

async function saveFile() {
  const api = window.clasp
  const { notify } = useNotifications()
  if (!api) return
  const { state } = usePatch()
  const { connections } = useConnections()
  const { routes } = useRoutes()
  const version = await api.getAppVersion().catch(() => '')
  const file = toPatchFile({
    app: `CLASP Bridge ${version}`.trim(),
    connections: connections.value as Connection[],
    extras: state.value.extras,
    names: state.value.names,
    jacks: state.value.jacks,
    sides: state.value.sides,
    routes: routes.value as SignalRoute[],
  })
  const result = await api.showSaveDialog({ title: 'Save the patch', defaultPath: 'my-patch.json', filters: FILTERS })
  if (result.canceled || !result.filePath) return
  const written = await api.writeFile(result.filePath, JSON.stringify(file, null, 2))
  if (written.success) notify(`Saved the patch: ${file.devices.length} devices, ${file.cables.length} cables`, 'success')
  else notify(`The patch was not saved: ${written.error}`, 'error')
}

async function openFile() {
  const api = window.clasp
  const { notify } = useNotifications()
  if (!api) return
  const result = await api.showOpenDialog({ title: 'Open a patch', filters: FILTERS })
  if (result.canceled || !result.filePaths?.length) return
  const read = await api.readFile(result.filePaths[0]!)
  if (!read.success) {
    notify(`The patch did not open: ${read.error}`, 'error')
    return
  }
  const file = parsePatchFile(read.content ?? '')
  if ('error' in file) {
    notify(file.error, 'error')
    return
  }
  const { replaceBoard } = usePatch()
  const { connections, add, edit } = useConnections()
  const { studio } = useStudio()

  // Devices in the file start on this Studio; ones already here with the
  // same id are replaced. Devices not in the file stay.
  let started = 0
  const secrets: string[] = []
  for (const d of file.devices) {
    const here = (connections.value as Connection[]).find((c) => c.id === d.id)
    if (here) edit(here.id)
    const ok = await add({ ...d, routerId: studio.value?.id })
    if (ok) started++
    secrets.push(...missingSecrets(d).map((s) => `${d.name}: ${s}`))
  }
  replaceBoard(
    { jacks: file.jacks, extras: file.extras, names: file.names, sides: file.sides ?? {} },
    [...file.cables, ...file.routes]
  )
  notify(
    `Opened the patch: ${started} of ${file.devices.length} devices started, ${file.cables.length} cables.` +
      (secrets.length ? ` Enter again: ${secrets.join(', ')}.` : ''),
    started === file.devices.length ? 'success' : 'warning'
  )
}

export function usePatchFile() {
  return { saveFile, openFile }
}
