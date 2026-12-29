<script setup lang="ts">
// Diagnostics: is it healthy (checks with what to do), who is falling
// behind and what they lose, what clients are told no, and the log. Every
// figure comes from the running relay; checks run when the page opens and
// when asked.
import { computed, nextTick, onMounted, ref, watch } from 'vue'
import { useRoute } from 'vue-router'
import Confirm from '../components/Confirm.vue'
import Icon from '../components/Icon.vue'
import LogPanel from '../components/LogPanel.vue'
import RefusedPanel from '../components/RefusedPanel.vue'
import { api, type Window } from '../lib/api'
import { STATE_PILL, STATE_WORDS, lost, type Behind, type Check, type ChecksBody, type DiagnosticsBody } from '../lib/diagnostics'
import { bytes, count, duration, speaks } from '../lib/format'
import { usePoll } from '../lib/poll'
import { allows } from '../lib/session'

const WINDOWS: { key: Window; label: string; words: string }[] = [
  { key: '1h', label: '1 h', words: 'the last hour' },
  { key: '24h', label: '24 h', words: 'the last day' },
  { key: '7d', label: '7 d', words: 'the last week' },
]
const saved = localStorage.getItem('clasp.window')
const win = ref<Window>(WINDOWS.some((w) => w.key === saved) ? (saved as Window) : '1h')
const words = computed(() => WINDOWS.find((w) => w.key === win.value)?.words ?? 'the last hour')

const { data, error, reload } = usePoll(() => api.get<DiagnosticsBody>(`/diagnostics?window=${win.value}`), 5000)
watch(win, (w) => {
  localStorage.setItem('clasp.window', w)
  void reload()
})

// Opened on one part (/diagnostics#log from Settings): bring it into view
// once the page has drawn it.
const route = useRoute()
const stop = watch(data, async (d) => {
  if (!d) return
  stop()
  if (!route.hash) return
  await nextTick()
  document.getElementById(route.hash.slice(1))?.scrollIntoView({ block: 'start' })
})

// Checks.
const checks = ref<ChecksBody | null>(null)
const running = ref(false)
const checkError = ref('')
async function run() {
  running.value = true
  checkError.value = ''
  try {
    checks.value = await api.get<ChecksBody>('/diagnostics/checks')
  } catch (e) {
    checkError.value = (e as Error).message
  } finally {
    running.value = false
  }
}
onMounted(run)

const ORDER: Record<string, number> = { bad: 0, warn: 1, ok: 2, off: 3 }
const live = computed(() => (checks.value?.checks ?? []).filter((c) => c.state !== 'off'))
const offChecks = computed(() => (checks.value?.checks ?? []).filter((c) => c.state === 'off'))
const needing = computed(() => live.value.filter((c) => c.state === 'bad' || c.state === 'warn'))
const groups = computed(() => {
  const by = new Map<string, Check[]>()
  for (const c of live.value) by.set(c.group, [...(by.get(c.group) ?? []), c])
  return [...by.entries()]
    .map(([group, list]) => ({ group, list: [...list].sort((a, b) => ORDER[a.state] - ORDER[b.state]) }))
    .sort((a, b) => ORDER[a.list[0].state] - ORDER[b.list[0].state])
})
const showOff = ref(false)
const summary = computed(() => {
  if (!checks.value) return null
  const bad = needing.value.filter((c) => c.state === 'bad').length
  const warn = needing.value.length - bad
  if (bad) return { kind: 'bad', text: `${bad} broken${warn ? `, ${warn} to look at` : ''}, of ${live.value.length} checks.` }
  if (warn) return { kind: 'warn', text: `${warn} to look at, of ${live.value.length} checks.` }
  return { kind: 'ok', text: `All ${live.value.length} checks pass.` }
})
const ranAt = computed(() => (checks.value ? new Date(checks.value.ran_at).toLocaleTimeString() : ''))

// Falling behind.
const notice = ref('')
const actionError = ref('')
async function disconnect(b: Behind) {
  actionError.value = ''
  try {
    await api.post(`/sessions/${encodeURIComponent(b.id)}/disconnect`, { reason: 'falling behind' })
    notice.value = `${b.name || 'The client'} was disconnected. It may reconnect and catch up on the latest values.`
    void reload()
  } catch (e) {
    actionError.value = (e as Error).message
  }
}
</script>

<template>
  <div class="page">
    <div class="page-head">
      <div class="intro">
        <h1 class="h" style="font-size: 34px">Diagnostics</h1>
        <span>Is it healthy, who is falling behind, what clients are told no, and what it logs.</span>
      </div>
      <div class="row" style="gap: 8px; flex-wrap: wrap">
        <div class="row" role="group" aria-label="Window" style="gap: 4px">
          <button v-for="w in WINDOWS" :key="w.key" class="btn sm" :class="{ p: win === w.key }" :aria-pressed="win === w.key" @click="win = w.key">{{ w.label }}</button>
        </div>
        <a v-if="allows('export')" class="btn" href="/api/support-bundle" download title="One JSON file: version, settings with secrets hidden, these checks, clients behind or refused, recent warnings, metrics">Support bundle</a>
      </div>
    </div>
    <p v-if="error" class="error">{{ error }}</p>

    <section class="card stack" style="gap: 12px">
      <div class="row" style="justify-content: space-between; flex-wrap: wrap; gap: 8px">
        <span class="lbl">Is it healthy</span>
        <div class="row" style="gap: 8px">
          <span v-if="ranAt" class="dim" style="font-size: 12px">Ran at {{ ranAt }}</span>
          <button class="btn sm" type="button" :disabled="running" @click="run">{{ running ? 'Checking...' : 'Run all' }}</button>
        </div>
      </div>
      <p v-if="checkError" class="error" style="margin: 0">{{ checkError }}</p>
      <div v-if="summary" :class="['banner', summary.kind]" role="status">
        <Icon :name="summary.kind === 'ok' ? 'check' : 'alert'" />
        <span>{{ summary.text }}</span>
      </div>
      <div v-for="g in groups" :key="g.group" class="stack" style="gap: 6px">
        <span class="dim" style="font-size: 12px; text-transform: uppercase; letter-spacing: 0.06em">{{ g.group }}</span>
        <div v-for="c in g.list" :key="c.id" class="row" style="gap: 12px; align-items: flex-start; padding: 6px 0; border-top: 1px solid var(--hair)">
          <span :class="['pill', STATE_PILL[c.state]]" style="min-width: 60px; justify-content: center">{{ STATE_WORDS[c.state] }}</span>
          <div class="stack" style="gap: 2px; flex: 1">
            <b style="font-weight: 600">{{ c.title }}</b>
            <span class="dim" style="font-size: 13px">{{ c.detail }}</span>
            <span v-if="c.fix" style="font-size: 13px"><b>What to do:</b> {{ c.fix }}</span>
          </div>
          <RouterLink v-if="c.flag" class="m dim" style="font-size: 12px; white-space: nowrap" :to="`/settings?flag=${encodeURIComponent(c.flag)}`">{{ c.flag }}</RouterLink>
        </div>
      </div>
      <div v-if="offChecks.length" class="stack" style="gap: 6px">
        <button class="btn sm" type="button" style="align-self: flex-start" :aria-expanded="showOff" @click="showOff = !showOff">
          {{ showOff ? 'Hide' : 'Show' }} {{ offChecks.length }} not in use here
        </button>
        <template v-if="showOff">
          <div v-for="c in offChecks" :key="c.id" class="row dim" style="gap: 12px; font-size: 13px">
            <span style="min-width: 60px">{{ c.title }}</span><span>{{ c.detail }}</span>
            <RouterLink v-if="c.flag" class="m" :to="`/settings?flag=${encodeURIComponent(c.flag)}`">{{ c.flag }}</RouterLink>
          </div>
        </template>
      </div>
    </section>

    <section v-if="data" class="card stack" style="gap: 12px">
      <span class="lbl">Who is falling behind</span>
      <p v-if="!data.behind.length" class="dim" style="margin: 0">Every client keeps up. A client shows here while messages wait for it, or once any were dropped for it.</p>
      <template v-else>
        <p v-if="notice" class="banner ok" role="status" style="margin: 0">{{ notice }}</p>
        <p v-if="actionError" class="error" style="margin: 0">{{ actionError }}</p>
        <div style="overflow-x: auto">
          <table class="t" style="min-width: 760px">
            <thead>
              <tr><th scope="col">Client</th><th scope="col" style="text-align: right">Waiting</th><th scope="col" style="text-align: right">Dropped</th><th scope="col">What it lost</th><th scope="col" style="text-align: right">Sent</th><th scope="col" /></tr>
            </thead>
            <tbody>
              <tr v-for="b in data.behind" :key="b.id">
                <td>
                  <RouterLink :to="`/clients?id=${encodeURIComponent(b.id)}`">{{ b.name || b.id.slice(0, 8) }}</RouterLink>
                  <div class="dim m" style="font-size: 12px">{{ speaks(b.transport) }}{{ b.address ? ` from ${b.address}` : '' }}, {{ duration(b.connected_s) }}</div>
                </td>
                <td class="m" style="text-align: right">{{ count(b.queued) }}<div class="dim" style="font-size: 12px">{{ bytes(b.queued_bytes) }}</div></td>
                <td class="m" style="text-align: right">{{ count(b.dropped) }}</td>
                <td style="font-size: 13px">{{ lost(b.drops) || 'Nothing yet' }}</td>
                <td class="m" style="text-align: right">{{ count(b.frames_out) }}</td>
                <td><Confirm v-if="allows('disconnect')" small label="Disconnect" confirm="Disconnect now" danger @yes="disconnect(b)" /></td>
              </tr>
            </tbody>
          </table>
        </div>
      </template>
      <details>
        <summary class="dim" style="font-size: 13px; cursor: pointer">What a client loses when it falls behind</summary>
        <div class="stack" style="gap: 6px; font-size: 13px; margin-top: 8px">
          <span>The relay keeps a send queue for each client. When it is full:</span>
          <span><b>Values</b> are not lost: a value waiting for an address is replaced by the newer one, so the client gets the latest.</span>
          <span><b>Events</b> are refused. A client that loses 1,000 events in 10 seconds is disconnected, so it reconnects and starts again from the current values instead of missing events without knowing.</span>
          <span><b>Stream, gesture and timeline frames</b> push out the oldest one waiting: the client gets the newest.</span>
          <span>Disconnecting only helps for a moment. The lasting fix is on the client's side: a faster link, or subscribing to less, with a narrower pattern or <code>max_rate</code> on the subscription.</span>
        </div>
      </details>
    </section>

    <RefusedPanel v-if="data" :refused="data.refused" :words="words" />
    <LogPanel v-if="data" :log="data.log" :warnings="data.warnings" @changed="reload" />
  </div>
</template>
