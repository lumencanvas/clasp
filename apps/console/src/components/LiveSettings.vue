<script setup lang="ts">
// Settings the relay changes while it runs, without a restart: for now
// the log level. Shown only when the host can change it.
import { onMounted, ref } from 'vue'
import { api } from '../lib/api'
import type { LogLevel } from '../lib/diagnostics'
import { allows } from '../lib/session'

const level = ref<LogLevel | null>(null)
onMounted(async () => {
  level.value = await api.get<LogLevel>('/log-level').catch(() => null)
})
</script>

<template>
  <div v-if="level" class="card stack" style="gap: 10px">
    <span class="lbl">Changes now, without a restart</span>
    <div class="row" style="gap: 12px; flex-wrap: wrap">
      <span class="pill teal">Live</span>
      <div class="stack" style="gap: 2px; flex: 1 1 260px">
        <span style="font-weight: 700">Log level <span class="m dim" style="font-weight: 400; font-size: 12px">RUST_LOG</span></span>
        <span class="m" style="font-size: 13px">{{ level.current }}</span>
        <span v-if="level.current !== level.started" class="dim" style="font-size: 13px">Changed while it runs; it goes back to <span class="m">{{ level.started }}</span> when the relay restarts.</span>
        <span v-else class="dim" style="font-size: 13px">What the relay started with. A change here lasts until the relay restarts; to keep one, start it with <span class="m">RUST_LOG</span> set.</span>
      </div>
      <RouterLink class="btn" to="/diagnostics#log">{{ allows('set_log_level') ? 'Change it' : 'See it' }}</RouterLink>
    </div>
  </div>
</template>
