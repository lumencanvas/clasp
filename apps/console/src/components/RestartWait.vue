<script setup lang="ts">
// While the relay restarts: wait until a relay that started after the one
// asked answers, then hand back what it says.
import { onBeforeUnmount, onMounted, ref } from 'vue'
import { api } from '../lib/api'
import type { ConfigBody } from '../lib/config'

const props = defineProps<{ before: number; why: string; moved: string | null; keepWithin: number }>()

// A console on every interface is opened by this machine's name.
const movedTo = (bind: string) => {
  const port = bind.slice(bind.lastIndexOf(':') + 1)
  const host = bind.slice(0, bind.lastIndexOf(':'))
  const shown = host === '0.0.0.0' || host === '[::]' || host === '::' ? location.hostname : host
  return `${location.protocol}//${shown}:${port}`
}
const emit = defineEmits<{ back: [body: ConfigBody] }>()

const seconds = ref(0)
const down = ref(false)
let timer: number | undefined
let asking = false

async function poll() {
  seconds.value += 1
  if (asking) return
  asking = true
  try {
    const body = await api.get<ConfigBody>('/config')
    if (body.view && body.view.started_at !== props.before) emit('back', body)
  } catch {
    down.value = true
  } finally {
    asking = false
  }
}

onMounted(() => (timer = window.setInterval(poll, 1000)))
onBeforeUnmount(() => window.clearInterval(timer))
</script>

<template>
  <div class="wait" role="status" aria-live="polite">
    <div class="card stack" style="gap: 10px; max-width: 520px">
      <span class="lbl">{{ why }}</span>
      <span class="h" style="font-size: 26px">{{ down ? 'Starting again' : 'Finishing what it was doing' }}</span>
      <span class="dim">Clients are told to reconnect and do so on their own. You stay signed in.</span>
      <p v-if="moved" class="banner info" style="margin: 0">
        <span>The console moves to <a :href="movedTo(moved)">{{ movedTo(moved) }}</a>. Open it there and keep the change within {{ Math.round(keepWithin / 60) }} minutes, or the relay comes back here on the settings before.</span>
      </p>
      <span class="m dim" style="font-size: 12px">{{ seconds }} s</span>
      <p v-if="seconds > 60" class="banner warn" style="margin: 0">
        <span>The relay has not come back yet. If it could not start on the change, it goes back to the settings before by itself: give it a moment, then look at the relay's log.</span>
      </p>
    </div>
  </div>
</template>

<style scoped>
.wait { position: fixed; inset: 0; z-index: 50; display: grid; place-items: center; padding: 20px; background: color-mix(in srgb, var(--paper) 85%, transparent); }
</style>
