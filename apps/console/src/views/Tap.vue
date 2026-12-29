<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref } from 'vue'
import { useRoute } from 'vue-router'
import CheckAs from '../components/CheckAs.vue'
import Icon from '../components/Icon.vue'
import SendSignal from '../components/SendSignal.vue'
import { api, who as nameOf, type Session } from '../lib/api'
import { clock, count, value } from '../lib/format'
import { allows, everywhere } from '../lib/session'

interface Item { k: 'set' | 'publish'; a: string; s?: string; v?: unknown; r?: number; w?: string; t: number }
interface Batch { items: Item[]; skipped: number; dropped: number }

const KEEP = 500
const TYPES = ['param', 'event', 'stream', 'gesture', 'timeline'] as const

const route = useRoute()
const patterns = ref(typeof route.query.patterns === 'string' ? route.query.patterns : everywhere())
// Only what one client wrote: from the Clients page, or picked here.
const writer = ref(typeof route.query.writer === 'string' ? route.query.writer : '')
const names = ref(new Map<string, string>())
onMounted(async () => {
  try {
    const list = await api.get<Session[]>('/sessions')
    names.value = new Map(list.map((x) => [x.id, nameOf(x)]))
  } catch {
    // Names are a courtesy; ids still show.
  }
  if (writer.value) start()
})
const who = (w?: string) => (w ? (names.value.get(w) ?? w) : '')
const types = ref<string[]>([])
const view = ref<'feed' | 'latest'>('feed')
const paused = ref(false)
const status = ref<'idle' | 'opening' | 'live' | 'closed'>('idle')
const error = ref('')
const feed = ref<Item[]>([])
const latest = ref(new Map<string, Item & { n: number }>())
const skipped = ref(0)
const dropped = ref(0)
const rate = ref(0)
let socket: WebSocket | null = null
let seen = 0
let rateTimer: number | undefined

function toggleType(t: string) {
  types.value = types.value.includes(t) ? types.value.filter((x) => x !== t) : [...types.value, t]
}

function start() {
  stop()
  error.value = ''
  status.value = 'opening'
  feed.value = []
  latest.value = new Map()
  skipped.value = 0
  const scheme = location.protocol === 'https:' ? 'wss' : 'ws'
  const query = new URLSearchParams({ patterns: patterns.value, types: types.value.join(',') })
  socket = new WebSocket(`${scheme}://${location.host}/api/tap?${query}`)
  socket.onopen = () => { status.value = 'live' }
  socket.onclose = (event) => {
    if (status.value === 'opening') error.value = 'The tap did not open. Check the patterns, or close another tap: at most 8 run at once.'
    else if (event.code !== 1000 && status.value === 'live') error.value = 'The tap closed. Your sign-in may have ended.'
    status.value = 'closed'
  }
  socket.onmessage = (event) => {
    const batch = JSON.parse(event.data) as Batch
    seen += batch.items.length + batch.skipped
    skipped.value += batch.skipped
    dropped.value = batch.dropped
    if (paused.value) return
    for (const item of batch.items) {
      const prior = latest.value.get(item.a)
      latest.value.set(item.a, { ...item, n: (prior?.n ?? 0) + 1 })
    }
    feed.value = [...batch.items.reverse(), ...feed.value].slice(0, KEEP)
  }
  window.clearInterval(rateTimer)
  rateTimer = window.setInterval(() => { rate.value = seen; seen = 0 }, 1000)
}

function stop() {
  if (socket) {
    // A closing socket's events must not touch the next tap's status.
    socket.onopen = socket.onclose = socket.onmessage = null
    socket.close(1000)
  }
  socket = null
  window.clearInterval(rateTimer)
  if (status.value !== 'idle') status.value = 'closed'
}

onUnmounted(stop)

const latestRows = computed(() => [...latest.value.values()].filter(mine).sort((a, b) => a.a.localeCompare(b.a)))
function mine(item: Item) {
  return !writer.value || item.w === writer.value
}
const shown = computed(() => feed.value.filter(mine))

function saveCapture() {
  const lines = [...feed.value].reverse().map((i) => JSON.stringify({ at: new Date(i.t).toISOString(), kind: kind(i), address: i.a, value: i.v ?? null, revision: i.r ?? null, writer: i.w ?? null }))
  const blob = new Blob([lines.join('\n') + '\n'], { type: 'application/x-ndjson' })
  const a = document.createElement('a')
  a.href = URL.createObjectURL(blob)
  a.download = `tap-${new Date().toISOString().slice(0, 19).replace(/[:T]/g, '-')}.jsonl`
  a.click()
  URL.revokeObjectURL(a.href)
}
const kind = (item: Item) => item.s ?? (item.k === 'set' ? 'param' : 'event')
</script>

<template>
  <div class="page">
    <div class="page-head">
      <div class="intro">
        <h1 class="h" style="font-size: 34px">Signal tap</h1>
        <span>Watch signals as they cross the server. The tap never slows real clients: when it cannot keep up, it skips and says how many.</span>
      </div>
    </div>

    <form class="card stack" style="gap: 12px" @submit.prevent="start">
      <div class="row">
        <label class="field" style="flex: 1 1 320px">
          <span class="lbl">Patterns, comma separated</span>
          <input v-model="patterns" class="in" spellcheck="false" placeholder="/stage/**, /sensors/*/temp" />
        </label>
        <div class="stack" style="gap: 6px">
          <span class="lbl">Signal types (none picked: all)</span>
          <div class="row" style="gap: 6px">
            <button v-for="t in TYPES" :key="t" type="button" class="btn sm" :aria-pressed="types.includes(t)" :style="types.includes(t) ? 'background: var(--ink); color: var(--paper)' : ''" @click="toggleType(t)">{{ t }}</button>
          </div>
        </div>
      </div>
      <div class="row">
        <button class="btn p" type="submit">{{ status === 'live' ? 'Restart tap' : 'Start tap' }}</button>
        <button v-if="status === 'live'" type="button" class="btn" @click="stop">Stop</button>
        <button v-if="status === 'live'" type="button" class="btn" :aria-pressed="paused" @click="paused = !paused">
          <Icon :name="paused ? 'play' : 'pause'" />{{ paused ? 'Resume' : 'Pause' }}
        </button>
        <div class="seg" role="group" aria-label="View">
          <button type="button" class="btn" :aria-pressed="view === 'feed'" @click="view = 'feed'">Feed</button>
          <button type="button" class="btn" :aria-pressed="view === 'latest'" @click="view = 'latest'">Latest per address</button>
        </div>
        <span class="spacer" style="flex: 1" />
        <span class="pill" :class="status === 'live' ? 'ok' : 'teal'">{{ status === 'live' ? `Live . ${count(rate)} a second` : status === 'opening' ? 'Opening' : 'Not running' }}</span>
        <span v-if="skipped" class="pill warn" title="Signals the page did not receive because more than 4,000 a second crossed these patterns. Narrow the patterns to see them all.">{{ count(skipped) }} skipped</span>
        <span v-if="dropped" class="pill warn" title="Signals the router did not hand to the tap because it fell behind. Real clients are not affected.">{{ count(dropped) }} dropped</span>
        <button v-if="allows('export') && feed.length" type="button" class="btn" @click="saveCapture">Save capture</button>
      </div>
      <div v-if="writer" class="row" style="gap: 8px">
        <span class="pill teal">Only from {{ who(writer) }}</span>
        <button type="button" class="btn sm" @click="writer = ''">Show everyone</button>
        <span class="dim" style="font-size: 12px">Values only: events do not record who sent them.</span>
      </div>
    </form>

    <p v-if="error" class="banner bad" role="alert">{{ error }}</p>

    <div class="card scroll" style="padding: 0; max-height: 62vh">
      <table v-if="view === 'feed'" class="t" style="min-width: 640px">
        <thead><tr><th scope="col">Time</th><th scope="col">Type</th><th scope="col">Address</th><th scope="col">Value</th><th scope="col">By</th></tr></thead>
        <tbody>
          <tr v-for="(item, i) in shown" :key="`${item.t}-${i}`">
            <td class="m dim" style="font-size: 12px">{{ clock(item.t) }}</td>
            <td><span class="pill" :class="kind(item)">{{ kind(item) }}</span></td>
            <td class="m" style="font-size: 12px">{{ item.a }}</td>
            <td class="m" style="font-size: 12px">{{ item.v === undefined ? '' : value(item.v, 120) }}</td>
            <td class="m dim" style="font-size: 12px">
              <button v-if="item.w && !item.w.includes(':')" type="button" class="link" :title="`Only show what ${who(item.w)} wrote`" @click="writer = item.w">{{ who(item.w) }}</button>
              <span v-else>{{ item.w ?? '' }}</span>
            </td>
          </tr>
        </tbody>
      </table>
      <table v-else class="t" style="min-width: 640px">
        <thead><tr><th scope="col">Address</th><th scope="col">Type</th><th scope="col">Latest</th><th scope="col">Seen</th><th scope="col">At</th></tr></thead>
        <tbody>
          <tr v-for="item in latestRows" :key="item.a">
            <td class="m" style="font-size: 12px">{{ item.a }}</td>
            <td><span class="pill" :class="kind(item)">{{ kind(item) }}</span></td>
            <td class="m" style="font-size: 12px">{{ item.v === undefined ? '' : value(item.v, 120) }}</td>
            <td class="m">{{ count(item.n) }}</td>
            <td class="m dim" style="font-size: 12px">{{ clock(item.t) }}</td>
          </tr>
        </tbody>
      </table>
      <div v-if="!shown.length" class="empty">{{ status === 'live' ? (writer && feed.length ? 'Nothing from this client yet.' : 'Listening. Nothing has crossed these patterns yet.') : 'Start the tap to watch signals.' }}</div>
    </div>

    <div class="cols">
      <SendSignal v-if="allows('write')" />
      <CheckAs />
    </div>
  </div>
</template>

<style scoped>
.cols { display: grid; grid-template-columns: repeat(auto-fit, minmax(340px, 1fr)); gap: 16px; align-items: start; }
</style>
