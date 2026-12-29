// Save and open patch files (lib/patch-file.ts) through the app's dialogs.

import type { Connection, SignalRoute } from '../lib/types'
import { missingSecrets, parsePatchFile, toPatchFile, type PatchFile } from '../lib/patch-file'
import { devicesIntoGateways, fileCablesOff } from '../lib/file-cables'
import { usePatch } from './usePatch'
import { useConnections } from './useConnections'
import { useRoutes } from './useRoutes'
import { useStudio } from './useStudio'
import { useNotifications } from './useNotifications'

const count = (n: number, one: string) => `${n} ${one}${n === 1 ? '' : 's'}`

const FILTERS = [
  { name: 'Patch files', extensions: ['json'] },
  { name: 'All files', extensions: ['*'] },
]

/** The patch on the board now, as a patch file: no secrets, no live values. */
async function currentPatch(): Promise<PatchFile> {
  const { state } = usePatch()
  const { connections } = useConnections()
  const { routes } = useRoutes()
  const version = await window.clasp?.getAppVersion().catch(() => '')
  return toPatchFile({
    app: `CLASP Bridge ${version ?? ''}`.trim(),
    connections: connections.value as Connection[],
    extras: state.value.extras,
    names: state.value.names,
    jacks: state.value.jacks,
    sides: state.value.sides,
    routes: routes.value as SignalRoute[],
  })
}

/**
 * Put a patch on the board. Devices in it start on this Studio; ones
 * already here with the same id are replaced, others stay. Says which
 * passwords and codes to enter again.
 */
async function applyPatch(file: PatchFile, from = 'the patch') {
  const { notify } = useNotifications()
  const { replaceBoard } = usePatch()
  const { connections, add, edit } = useConnections()
  const { studio } = useStudio()
  let started = 0
  const secrets: string[] = [...(file.leftOut ?? [])]
  // Judged against the devices here before the file's replace any.
  const cables = fileCablesOff([...file.cables, ...file.routes], file.devices, connections.value as Connection[])
  const clashing = devicesIntoGateways(file.devices, connections.value as Connection[])
  for (const d of file.devices) {
    if (clashing.includes(d)) continue
    const here = (connections.value as Connection[]).find((c) => c.id === d.id)
    if (here) edit(here.id)
    const ok = await add({ ...d, routerId: studio.value?.id })
    if (ok) started++
    secrets.push(...missingSecrets(d).map((s) => `${d.name}: ${s}`))
  }
  replaceBoard(
    { jacks: file.jacks, extras: file.extras, names: file.names, sides: file.sides ?? {} },
    cables.routes
  )
  const refused = file.refused ?? 0
  notify(
    `Opened ${from}: ${started} of ${count(file.devices.length, 'device')} started, ${count(file.cables.length, 'cable')}.` +
      (refused ? ` ${count(refused, 'device')} left out: a file can add devices, not routers or relays.` : '') +
      (clashing.length ? ` Not started: ${clashing.map((d) => d.name).join(', ')}, whose addresses are a PLC's: what ${clashing.length === 1 ? 'it receives' : 'they receive'} would be written to it. Give ${clashing.length === 1 ? 'it' : 'each'} another address prefix to use ${clashing.length === 1 ? 'it' : 'them'}.` : '') +
      (secrets.length ? ` Enter again: ${secrets.join(', ')}.` : '') +
      (file.writesOff?.length ? ` Writes are off on ${file.writesOff.join(', ')}: a file never turns them on, so turn them on in each to write.` : '') +
      (cables.off ? ` ${count(cables.off, 'cable')} into devices already here ${cables.off === 1 ? 'is' : 'are'} bypassed: a file never writes to a PLC it did not bring, so turn ${cables.off === 1 ? 'it' : 'them'} back on to use ${cables.off === 1 ? 'it' : 'them'}.` : ''),
    started === file.devices.length && !refused && !clashing.length && !file.writesOff?.length && !cables.off ? 'success' : 'warning'
  )
}

async function saveFile() {
  const api = window.clasp
  const { notify } = useNotifications()
  if (!api) return
  const file = await currentPatch()
  const result = await api.showSaveDialog({ title: 'Save the patch', defaultPath: 'my-patch.json', filters: FILTERS })
  if (result.canceled || !result.filePath) return
  const written = await api.writeFile(result.filePath, JSON.stringify(file, null, 2))
  if (written.success) notify(`Saved the patch: ${count(file.devices.length, 'device')}, ${count(file.cables.length, 'cable')}`, 'success')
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
  await applyPatch(file)
}

export function usePatchFile() {
  return { saveFile, openFile, currentPatch, applyPatch, count }
}
