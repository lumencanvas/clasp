<script setup lang="ts">
// What a new relay with nothing connected shows: the facts that matter now
// and the next steps, each with the one place that does it.
import { computed } from 'vue'
import { listener, loopbackOnly } from '../lib/reach'
import { app, has } from '../lib/session'

const ws = computed(() => listener('websocket'))
const local = computed(() => loopbackOnly())
const doors = computed(() =>
  (app.host?.listeners ?? [])
    .filter((l) => /^(websocket|quic|mqtt|osc)/i.test(l.name))
    .map((l) => `${l.name} ${l.address}`),
)

// A journal kept only in memory (--journal-memory) is lost on restart.
const onDisk = computed(() => has('persist') || has('journal_disk'))

const facts = computed(() => [
  { k: 'Listening at', v: ws.value?.address ?? 'WebSocket is off', n: local.value ? 'this machine only' : 'every network this machine is on' },
  { k: 'Sign-in', v: has('auth') ? 'On' : 'Off', n: has('auth') ? 'every client needs a token' : 'anyone who reaches it may read and write' },
  { k: 'Values', v: onDisk.value ? 'Kept on disk' : 'In memory', n: onDisk.value ? 'they survive a restart' : 'a restart forgets them' },
  { k: 'Ways in', v: String(doors.value.length), n: doors.value.join(', ') },
])

const next = computed(() => {
  const out: { t: string; why: string; to?: string; b: string; flag?: string }[] = [
    { t: 'Connect something', why: 'An SDK, the CLI, an OSC or MQTT device, or gear through the Bridge app. You get the lines to paste.', to: '/connect', b: 'Connect something' },
  ]
  if (!has('auth') && !local.value) {
    out.push({ t: 'Turn on sign-in', why: 'Before this relay leaves the bench, so only clients with a token get in.', flag: '--auth-port 7350', b: 'How' })
  }
  if (!onDisk.value) {
    out.push({ t: 'Keep values on disk', why: 'So a restart brings every value back.', flag: '--persist /var/lib/clasp/state.bin', b: 'How' })
  }
  return out
})
</script>

<template>
  <section class="card stack" style="gap: 16px">
    <div class="stack" style="gap: 4px">
      <span class="lbl">Your relay is running</span>
      <span style="font-size: 18px; font-weight: 700">Nothing has connected yet.</span>
    </div>
    <div class="facts">
      <div v-for="f in facts" :key="f.k" class="stack" style="gap: 2px">
        <span class="lbl">{{ f.k }}</span>
        <span class="m" style="font-weight: 700; word-break: break-all">{{ f.v }}</span>
        <span class="dim" style="font-size: 12px">{{ f.n }}</span>
      </div>
    </div>
    <div class="stack" style="gap: 0">
      <span class="lbl" style="padding-bottom: 6px">Do next</span>
      <div v-for="n in next" :key="n.t" class="row step">
        <div class="stack" style="gap: 2px; flex: 1 1 320px">
          <span style="font-weight: 700">{{ n.t }}</span>
          <span class="dim">{{ n.why }}</span>
          <code v-if="n.flag" style="align-self: flex-start">{{ n.flag }}</code>
        </div>
        <RouterLink v-if="n.to" class="btn p" :to="n.to">{{ n.b }}</RouterLink>
        <RouterLink v-else class="btn" to="/settings">See the settings</RouterLink>
      </div>
    </div>
  </section>
</template>

<style scoped>
.facts { display: grid; grid-template-columns: repeat(auto-fit, minmax(180px, 1fr)); gap: 16px; }
.step { padding: 12px 0; border-top: 1px solid var(--hair); justify-content: space-between; }
</style>
