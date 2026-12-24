import { ref, readonly } from 'vue'
import { useElectron } from './useElectron'
import { useRouters } from './useRouters'
import { useConnections } from './useConnections'
import { useRoutes } from './useRoutes'
import { useNotifications } from './useNotifications'
import { getPreset } from '../presets/index.js'

// 0-based, as OnboardingModal shows them: welcome, use case, done.
const step = ref(0)
const selectedUseCase = ref<string | null>(null)
const visible = ref(false)

function nextStep() {
  step.value++
}

function prevStep() {
  step.value--
}

function selectUseCase(useCase: string) {
  selectedUseCase.value = useCase
}

function goToStep(s: number) {
  step.value = s
}

async function checkFirstRun() {
  const { invoke } = useElectron()
  try {
    const isFirst = await invoke<boolean>('isFirstRun')
    if (isFirst) visible.value = true
  } catch { /* ignore */ }
}

async function applyPreset(presetId: string) {
  const preset = getPreset(presetId)
  if (!preset) return

  const { notify } = useNotifications()
  const { add: addRouter, availableRouters } = useRouters()
  const { add: addConnection } = useConnections()
  const { add: addRoute } = useRoutes()

  // A router that already runs is used; a second one would want its port.
  if (availableRouters.value.length === 0) {
    for (const config of preset.servers.filter((s: any) => s.type === 'clasp')) {
      if (!(await addRouter({ ...config } as any))) return
    }
  }

  const router = availableRouters.value[0]
  if (!router) return
  let failed = 0
  const stamp = `${preset.id}-${Date.now()}`
  const connections = preset.servers.filter((s: any) => s.type !== 'clasp')
  for (const [i, config] of connections.entries()) {
    if (!(await addConnection({ ...config, id: `${stamp}-c${i}`, protocol: config.type, routerId: router.id } as any))) failed++
  }

  for (const [i, mapping] of preset.mappings.entries()) {
    addRoute({ ...mapping, id: `${stamp}-r${i}`, enabled: true } as any)
  }

  if (failed) {
    notify(`Applied "${preset.name}" preset, but ${failed} connection(s) did not start`, 'warning')
    return
  }
  notify(`Applied "${preset.name}" preset on router "${router.name}"`, 'success')
}

async function finish() {
  visible.value = false
  const { invoke } = useElectron()
  try {
    await invoke('setFirstRunComplete')
  } catch { /* ignore */ }
}

function skip() {
  visible.value = false
}

export function useOnboarding() {
  return {
    step: readonly(step),
    selectedUseCase: readonly(selectedUseCase),
    visible: readonly(visible),
    nextStep,
    prevStep,
    selectUseCase,
    goToStep,
    checkFirstRun,
    applyPreset,
    finish,
    skip,
  }
}
