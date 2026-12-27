<script setup lang="ts">
// The log: its level, changed while the relay runs, the warnings it logged
// lately, and the raw metrics when the relay records them.
import { computed, ref } from 'vue'
import { api } from '../lib/api'
import type { LogLevel, LogLine } from '../lib/diagnostics'
import { ago, clock } from '../lib/format'
import { allows, has } from '../lib/session'

const props = defineProps<{ log: LogLevel | null; warnings: LogLine[] | null }>()
const emit = defineEmits<{ changed: [] }>()

const PRESETS = [
  { label: 'Normal', filter: 'info' },
  { label: 'Quieter', filter: 'warn' },
  { label: 'Router detail', filter: 'info,clasp_router=debug' },
  { label: 'Everything', filter: 'debug' },
]

/** Whether two filters say the same, leaving out the quiet rustls line the relay adds. */
function same(a: string, b: string): boolean {
  const parts = (text: string) => new Set(text.split(',').map((d) => d.trim()).filter((d) => d && d !== 'rustls=error'))
  const x = parts(a)
  const y = parts(b)
  return x.size === y.size && [...x].every((d) => y.has(d))
}

const filter = ref('')
const busy = ref(false)
const problem = ref('')
const done = ref('')

async function apply(text: string) {
  busy.value = true
  problem.value = ''
  done.value = ''
  try {
    const level = await api.post<LogLevel>('/log-level', { filter: text })
    done.value = `Now logging ${level.current}, until the relay restarts.`
    filter.value = ''
    emit('changed')
  } catch (e) {
    problem.value = (e as Error).message
  } finally {
    busy.value = false
  }
}

const find = ref('')
const shown = computed(() => {
  const all = props.warnings ?? []
  const q = find.value.trim().toLowerCase()
  return (q ? all.filter((l) => l.message.toLowerCase().includes(q) || l.target.toLowerCase().includes(q)) : all).slice(0, 100)
})

const metrics = ref<string | null>(null)
const metricsError = ref('')
const metricsFind = ref('')
async function loadMetrics() {
  metricsError.value = ''
  try {
    const response = await fetch('/api/metrics', { credentials: 'same-origin' })
    if (!response.ok) throw new Error((await response.json()).error ?? `The console answered ${response.status}.`)
    metrics.value = await response.text()
  } catch (e) {
    metricsError.value = (e as Error).message
  }
}
const metricLines = computed(() => {
  const lines = (metrics.value ?? '').split('\n').filter((l) => l && !l.startsWith('#'))
  const q = metricsFind.value.trim()
  return (q ? lines.filter((l) => l.includes(q)) : lines).slice(0, 400)
})
</script>

<template>
  <section id="log" class="card stack" style="gap: 12px; scroll-margin-top: 16px">
    <div class="row" style="justify-content: space-between; flex-wrap: wrap; gap: 8px">
      <span class="lbl">Log level</span>
      <span v-if="log" class="pill teal">Live until restart</span>
    </div>
    <p v-if="!log" class="dim" style="margin: 0">The program this console runs in sets its own log level.</p>
    <template v-else>
      <div class="row" style="gap: 28px; flex-wrap: wrap">
        <div class="stack"><span class="dim" style="font-size: 12px">Now</span><span class="m">{{ log.current }}</span></div>
        <div class="stack"><span class="dim" style="font-size: 12px">At start</span><span class="m">{{ log.started }}</span></div>
      </div>
      <template v-if="allows('set_log_level')">
        <div class="row" style="gap: 6px; flex-wrap: wrap">
          <button v-for="p in PRESETS" :key="p.filter" class="btn sm" type="button" :disabled="busy || same(log.current, p.filter)" @click="apply(p.filter)">{{ p.label }} <span class="dim m">{{ p.filter }}</span></button>
          <button v-if="!same(log.current, log.started)" class="btn sm" type="button" :disabled="busy" @click="apply(log.started)">Back to the start</button>
        </div>
        <form class="row" style="gap: 8px; flex-wrap: wrap" @submit.prevent="apply(filter)">
          <input v-model="filter" class="in m" style="flex: 1 1 260px" placeholder="info,clasp_router=debug" spellcheck="false" aria-label="Log filter" />
          <button class="btn p" type="submit" :disabled="busy || !filter.trim()">Use this filter</button>
        </form>
        <span class="dim" style="font-size: 12px">Spelled as <code>RUST_LOG</code> is: a level, then module=level pairs. Debug logs a line for much of what clients do, so a busy relay writes a lot. To keep a level across restarts, start the relay with <code>RUST_LOG</code> set.</span>
      </template>
      <p v-if="problem" class="error" style="margin: 0">{{ problem }}</p>
      <p v-if="done" class="banner ok" role="status" style="margin: 0">{{ done }}</p>
    </template>
  </section>

  <section class="card stack" style="gap: 12px">
    <div class="row" style="justify-content: space-between; flex-wrap: wrap; gap: 8px">
      <span class="lbl">Warnings and errors lately</span>
      <input v-if="warnings && warnings.length" v-model="find" class="in" style="max-width: 260px" placeholder="Find" aria-label="Find in warnings" />
    </div>
    <p v-if="!warnings" class="dim" style="margin: 0">This host keeps no copy of its log for the console. Its own log has everything.</p>
    <p v-else-if="!warnings.length" class="dim" style="margin: 0">Nothing logged above info since the relay started.</p>
    <div v-else style="overflow-x: auto">
      <table class="t" style="min-width: 640px">
        <thead><tr><th scope="col">When</th><th scope="col" /><th scope="col">What</th></tr></thead>
        <tbody>
          <tr v-for="(l, i) in shown" :key="i">
            <td class="m" style="white-space: nowrap" :title="ago(l.at)">{{ clock(l.at).slice(0, 8) }}</td>
            <td><span :class="['pill', l.level === 'ERROR' ? 'bad' : 'warn']">{{ l.level === 'ERROR' ? 'Error' : 'Warning' }}</span></td>
            <td class="m" style="font-size: 12px; white-space: normal; overflow-wrap: anywhere">{{ l.message }} <span class="dim">{{ l.target }}</span></td>
          </tr>
        </tbody>
      </table>
    </div>
    <span v-if="warnings && warnings.length" class="dim" style="font-size: 12px">The newest 200 are kept, in memory, with tokens and passwords taken out.</span>
  </section>

  <section class="card stack" style="gap: 12px">
    <span class="lbl">Raw metrics</span>
    <p v-if="!has('metrics')" class="dim" style="margin: 0">
      This relay records no metrics. Start it with <code>--metrics-port 9090</code> and it counts deliveries, drops, latency and more, served there for Prometheus and shown here.
      <RouterLink to="/settings?flag=--metrics-port">Set it</RouterLink>
    </p>
    <template v-else>
      <div class="row" style="gap: 8px; flex-wrap: wrap">
        <button class="btn" type="button" @click="loadMetrics">{{ metrics === null ? 'Show the metrics' : 'Read them again' }}</button>
        <input v-if="metrics !== null" v-model="metricsFind" class="in m" style="flex: 1 1 220px" placeholder="clasp_deliveries" spellcheck="false" aria-label="Find a metric" />
      </div>
      <p v-if="metricsError" class="error" style="margin: 0">{{ metricsError }}</p>
      <pre v-if="metrics !== null" class="m" style="max-height: 360px; overflow: auto; font-size: 12px; margin: 0">{{ metricLines.join('\n') || 'No metric matches.' }}</pre>
    </template>
  </section>
</template>
