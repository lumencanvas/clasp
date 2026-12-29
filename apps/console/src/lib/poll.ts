// Fetch now and every `ms` while the page is open and visible.
import { onMounted, onUnmounted, ref, type Ref } from 'vue'

export function usePoll<T>(load: () => Promise<T>, ms: number): { data: Ref<T | null>; error: Ref<string>; reload: () => Promise<void> } {
  const data = ref<T | null>(null) as Ref<T | null>
  const error = ref('')
  let timer: number | undefined
  // Only the newest request's answer is kept: one sent before a reload
  // (a changed window or filter) is dropped when it lands late.
  let asked = 0
  let out = 0
  async function reload() {
    const mine = ++asked
    out++
    try {
      const got = await load()
      if (mine !== asked) return
      data.value = got
      error.value = ''
    } catch (e) {
      if (mine === asked) error.value = (e as Error).message
    } finally {
      out--
    }
  }
  // A timed poll waits for the last one, so a slow link still shows answers.
  function tick() {
    if (document.visibilityState === 'visible' && out === 0) void reload()
  }
  onMounted(() => {
    void reload()
    timer = window.setInterval(tick, ms)
  })
  onUnmounted(() => window.clearInterval(timer))
  return { data, error, reload }
}
