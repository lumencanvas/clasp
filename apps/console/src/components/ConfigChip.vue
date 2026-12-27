<script setup lang="ts">
// A chip in the top bar for a settings change that needs someone, seen
// from any page: one to keep before it goes back by itself, one waiting
// for a restart, or a relay started in safe mode.
import { computed, onMounted, onUnmounted, ref } from 'vue'
import { api } from '../lib/api'
import type { ConfigBody } from '../lib/config'
import { usePoll } from '../lib/poll'

const { data } = usePoll(() => api.get<ConfigBody>('/config'), 15000)

const now = ref(Date.now())
let timer: number | undefined
onMounted(() => (timer = window.setInterval(() => (now.value = Date.now()), 1000)))
onUnmounted(() => window.clearInterval(timer))

const view = computed(() => data.value?.view ?? null)

const chip = computed(() => {
  const v = view.value
  if (!v) return null
  const by = v.trial?.running ? v.trial.keep_by : null
  if (by) {
    const left = Math.max(0, by - Math.floor(now.value / 1000))
    const clock = `${Math.floor(left / 60)}:${String(left % 60).padStart(2, '0')}`
    return { level: 'bad', text: `Keep the change: ${clock}`, title: 'A settings change goes back by itself unless it is kept' }
  }
  if (v.trial && !v.trial.running) return { level: 'warn', text: 'Restart needed', title: 'A settings change applies when the relay restarts' }
  if (v.safe_mode) return { level: 'warn', text: 'Safe mode', title: 'The relay runs on its command line alone; settings saved in the console wait' }
  return null
})
</script>

<template>
  <RouterLink v-if="chip" to="/settings" class="pill" :class="chip.level" :title="chip.title" style="text-decoration: none">
    {{ chip.text }}
  </RouterLink>
</template>
