// How the app looks and how much it shows: Simple or Pro, Pegboard (day)
// or Workbench (night). Both persist.

import { ref, watch } from 'vue'
import { loadFromStorage, saveToStorage } from './useStorage'

export type Mode = 'simple' | 'pro'
export type Skin = 'pegboard' | 'workbench'

const mode = ref<Mode>(loadFromStorage<Mode>('mode', 'simple'))
const skin = ref<Skin>(
  loadFromStorage<Skin | null>('skin', null) ??
    (window.matchMedia?.('(prefers-color-scheme: dark)').matches ? 'workbench' : 'pegboard')
)
const monitorOpen = ref(false)

function applySkin() {
  document.documentElement.classList.toggle('skin-workbench', skin.value === 'workbench')
}
applySkin()

watch(mode, (m) => saveToStorage('mode', m))
watch(skin, (s) => {
  saveToStorage('skin', s)
  applySkin()
})

export function useUi() {
  return { mode, skin, monitorOpen }
}
