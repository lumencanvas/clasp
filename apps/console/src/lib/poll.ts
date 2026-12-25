// Fetch now and every `ms` while the page is open and visible.
import { onMounted, onUnmounted, ref, type Ref } from 'vue'

export function usePoll<T>(load: () => Promise<T>, ms: number): { data: Ref<T | null>; error: Ref<string>; reload: () => Promise<void> } {
  const data = ref<T | null>(null) as Ref<T | null>
  const error = ref('')
  let timer: number | undefined
  async function reload() {
    try {
      data.value = await load()
      error.value = ''
    } catch (e) {
      error.value = (e as Error).message
    }
  }
  function tick() {
    if (document.visibilityState === 'visible') void reload()
  }
  onMounted(() => {
    void reload()
    timer = window.setInterval(tick, ms)
  })
  onUnmounted(() => window.clearInterval(timer))
  return { data, error, reload }
}
