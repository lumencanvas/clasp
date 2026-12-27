<script setup lang="ts">
// What the relay remembers of past writes: search the record, and see a
// part of the address space as it was at a moment, with a way to put those
// values back (an ordinary, audited set of each).
import { computed, onMounted, ref, shallowRef } from 'vue'
import Confirm from '../components/Confirm.vue'
import Icon from '../components/Icon.vue'
import { api, type Param, type Value } from '../lib/api'
import { ago, count, value as show } from '../lib/format'
import { allows, has, home } from '../lib/session'

interface Entry { seq: number; at: number; writer: string; address: string; kind: string; value: Value; revision?: number }
interface Facts { backend: string; entries: number; oldest?: number; newest?: number; keeps?: string }
interface Page { entries: Entry[]; scanned: number; complete: boolean; reached?: number }
interface Then { at: number; values: Entry[]; scanned: number; complete: boolean; reached?: number }

const KINDS = ['param', 'event', 'stream', 'gesture', 'timeline'] as const
const WINDOWS = [
  { key: '15m', label: 'Last 15 minutes', ms: 15 * 60_000 },
  { key: '1h', label: 'Last hour', ms: 3_600_000 },
  { key: '24h', label: 'Last day', ms: 86_400_000 },
  { key: 'all', label: 'Everything kept', ms: 0 },
]

const facts = shallowRef<Facts | null>(null)
const error = ref('')
onMounted(async () => {
  if (!has('journal')) return
  try {
    facts.value = await api.get<Facts>('/history')
  } catch (e) {
    error.value = (e as Error).message
  }
})

// Search.
const pattern = ref(home())
const writer = ref('')
const kinds = ref<string[]>([])
const window = ref('1h')
const page = shallowRef<Page | null>(null)
const searching = ref(false)
const searchError = ref('')

async function search() {
  searching.value = true
  searchError.value = ''
  const w = WINDOWS.find((x) => x.key === window.value)
  const q = new URLSearchParams({ pattern: pattern.value.trim() || home(), limit: '300' })
  if (w?.ms) q.set('from', String(Date.now() - w.ms))
  if (writer.value.trim()) q.set('writer', writer.value.trim())
  if (kinds.value.length) q.set('kinds', kinds.value.join(','))
  try {
    page.value = await api.get<Page>(`/history/search?${q}`)
  } catch (e) {
    searchError.value = (e as Error).message
  } finally {
    searching.value = false
  }
}

function toggleKind(k: string) {
  kinds.value = kinds.value.includes(k) ? kinds.value.filter((x) => x !== k) : [...kinds.value, k]
}

function save() {
  const lines = (page.value?.entries ?? []).map((e) => JSON.stringify(e))
  const blob = new Blob([lines.join('\n') + '\n'], { type: 'application/x-ndjson' })
  const a = document.createElement('a')
  a.href = URL.createObjectURL(blob)
  a.download = `history-${new Date().toISOString().slice(0, 19).replace(/[:T]/g, '-')}.jsonl`
  a.click()
  URL.revokeObjectURL(a.href)
}

const clock = (ms: number) => new Date(ms).toLocaleString('en-US', { month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit', second: '2-digit' })

// Back in time.
const local = (ms: number) => {
  const d = new Date(ms - new Date(ms).getTimezoneOffset() * 60_000)
  return d.toISOString().slice(0, 19)
}
const thenPattern = ref(home())
const thenAt = ref(local(Date.now() - 3_600_000))
const then = shallowRef<Then | null>(null)
const now = shallowRef<Map<string, Value>>(new Map())
const picked = ref<Set<string>>(new Set())
const looking = ref(false)
const thenError = ref('')
const restored = ref('')

const rows = computed(() =>
  (then.value?.values ?? []).map((e) => {
    const current = now.value.has(e.address) ? now.value.get(e.address) : undefined
    return { ...e, now: current, held: now.value.has(e.address), differs: JSON.stringify(current) !== JSON.stringify(e.value) }
  }),
)
const differing = computed(() => rows.value.filter((r) => r.differs))

async function look(keepNote = false) {
  looking.value = true
  thenError.value = ''
  if (!keepNote) restored.value = ''
  // The input holds whole seconds: the moment picked is the end of that second.
  const at = new Date(thenAt.value).getTime() + 999
  const p = thenPattern.value.trim() || home()
  try {
    const [t, current] = await Promise.all([
      api.get<Then>(`/history/at?pattern=${encodeURIComponent(p)}&at=${at}`),
      api.get<{ params: Param[] }>(`/params?pattern=${encodeURIComponent(p)}&limit=2000`),
    ])
    then.value = t
    now.value = new Map(current.params.map((x) => [x.address, x.value]))
    picked.value = new Set(rows.value.filter((r) => r.differs).map((r) => r.address))
  } catch (e) {
    thenError.value = (e as Error).message
  } finally {
    looking.value = false
  }
}

function pick(address: string) {
  const next = new Set(picked.value)
  if (next.has(address)) next.delete(address)
  else next.add(address)
  picked.value = next
}

async function putBack() {
  const chosen = rows.value.filter((r) => picked.value.has(r.address))
  let done = 0
  const failed: string[] = []
  for (const r of chosen) {
    try {
      await api.post('/params', { address: r.address, value: r.value })
      done++
    } catch (e) {
      failed.push(`${r.address}: ${(e as Error).message}`)
    }
  }
  restored.value = `Put back ${done} of ${chosen.length}.${failed.length ? ` Not set: ${failed.join('; ')}` : ''}`
  await look(true)
}
</script>

<template>
  <div class="page">
    <div class="page-head">
      <div class="intro">
        <h1 class="h" style="font-size: 34px">History</h1>
        <span>What the relay remembers of past writes. Find who set what and when, see part of the address space as it was, and put old values back.</span>
      </div>
    </div>

    <div v-if="!has('journal')" class="banner warn">
      <Icon name="alert" />
      <div class="stack" style="gap: 4px">
        <b>This relay keeps no record of writes.</b>
        <span>Start it with <code>--journal ./journal.db</code> (kept on disk) or <code>--journal-memory</code> (kept until a restart), on a relay built with the <code>journal</code> feature. Set it on <RouterLink to="/settings">Settings</RouterLink>.</span>
      </div>
    </div>

    <template v-else>
      <p v-if="error" class="error">{{ error }}</p>
      <div v-if="facts" class="row card" style="gap: 28px; flex-wrap: wrap">
        <div class="stack"><span class="lbl">Kept in</span><span class="m">{{ facts.backend }}</span></div>
        <div class="stack"><span class="lbl">Entries</span><span class="m">{{ count(facts.entries) }}</span></div>
        <div v-if="facts.oldest" class="stack"><span class="lbl">From</span><span class="m">{{ clock(facts.oldest) }} ({{ ago(facts.oldest) }})</span></div>
        <div v-if="facts.newest" class="stack"><span class="lbl">To</span><span class="m">{{ ago(facts.newest) }}</span></div>
        <div v-if="facts.keeps" class="stack"><span class="lbl">Keeps</span><span>{{ facts.keeps }}</span></div>
      </div>

      <section class="card stack" style="gap: 12px">
        <span class="lbl">Search</span>
        <form class="row" style="gap: 8px; flex-wrap: wrap; align-items: flex-end" @submit.prevent="search">
          <label class="stack" style="gap: 4px; flex: 1 1 220px">
            <span class="dim" style="font-size: 12px">Addresses</span>
            <input v-model="pattern" class="in m" placeholder="/lights/**" spellcheck="false" />
          </label>
          <label class="stack" style="gap: 4px; flex: 0 1 180px">
            <span class="dim" style="font-size: 12px">Written by</span>
            <input v-model="writer" class="in m" placeholder="any" spellcheck="false" />
          </label>
          <label class="stack" style="gap: 4px; flex: 0 1 180px">
            <span class="dim" style="font-size: 12px">When</span>
            <select v-model="window" class="in"><option v-for="w in WINDOWS" :key="w.key" :value="w.key">{{ w.label }}</option></select>
          </label>
          <button class="btn p" type="submit" :disabled="searching">{{ searching ? 'Searching...' : 'Search' }}</button>
        </form>
        <div class="row" style="gap: 6px; flex-wrap: wrap" role="group" aria-label="Kinds">
          <button v-for="k in KINDS" :key="k" type="button" class="btn sm" :class="{ p: kinds.includes(k) }" :aria-pressed="kinds.includes(k)" @click="toggleKind(k)">{{ k }}</button>
          <span class="dim" style="font-size: 12px; align-self: center">{{ kinds.length ? '' : 'All kinds' }}</span>
        </div>
        <p v-if="searchError" class="error" style="margin: 0">{{ searchError }}</p>
        <template v-if="page">
          <div class="row" style="justify-content: space-between; font-size: 12px">
            <span class="dim">{{ page.entries.length ? `${page.entries.length} found, newest first` : 'Nothing found' }}. Read {{ count(page.scanned) }} entries{{ page.complete ? '.' : `, back to ${page.reached ? clock(page.reached) : 'the start'}; anything older was not read: narrow the time or the addresses.` }}</span>
            <button v-if="page.entries.length" class="btn sm" type="button" @click="save">Save as JSON Lines</button>
          </div>
          <div v-if="page.entries.length" style="overflow-x: auto">
            <table class="t" style="min-width: 720px">
              <thead><tr><th scope="col">When</th><th scope="col">Kind</th><th scope="col">Address</th><th scope="col">Value</th><th scope="col">By</th></tr></thead>
              <tbody>
                <tr v-for="e in page.entries" :key="e.seq">
                  <td class="m" style="white-space: nowrap">{{ clock(e.at) }}</td>
                  <td class="m">{{ e.kind }}</td>
                  <td class="m"><RouterLink :to="`/addresses?at=${encodeURIComponent(e.address)}`">{{ e.address }}</RouterLink></td>
                  <td class="m">{{ show(e.value) }}</td>
                  <td class="m">{{ e.writer }}</td>
                </tr>
              </tbody>
            </table>
          </div>
        </template>
      </section>

      <section class="card stack" style="gap: 12px">
        <span class="lbl">Go back in time</span>
        <span class="dim" style="font-size: 13px">Each address's last value at a moment, next to its value now. Pick the ones to put back: each is set again as you would set it by hand, and audited.</span>
        <form class="row" style="gap: 8px; flex-wrap: wrap; align-items: flex-end" @submit.prevent="look()">
          <label class="stack" style="gap: 4px; flex: 1 1 220px">
            <span class="dim" style="font-size: 12px">Addresses</span>
            <input v-model="thenPattern" class="in m" placeholder="/lights/**" spellcheck="false" />
          </label>
          <label class="stack" style="gap: 4px">
            <span class="dim" style="font-size: 12px">At</span>
            <input v-model="thenAt" class="in m" type="datetime-local" step="1" />
          </label>
          <button class="btn p" type="submit" :disabled="looking">{{ looking ? 'Looking...' : 'Show' }}</button>
        </form>
        <p v-if="thenError" class="error" style="margin: 0">{{ thenError }}</p>
        <p v-if="restored" class="banner ok" role="status" style="margin: 0">{{ restored }}</p>
        <template v-if="then">
          <span class="dim" style="font-size: 12px">
            {{ rows.length }} {{ rows.length === 1 ? 'address' : 'addresses' }}, {{ differing.length }} different now.
            <template v-if="!then.complete"> Read the newest {{ count(then.scanned) }} entries, back to {{ then.reached ? clock(then.reached) : 'the start' }}: an address last written before then is missing.</template>
            Values set before the record began are not shown.
          </span>
          <div v-if="rows.length" style="overflow-x: auto">
            <table class="t" style="min-width: 680px">
              <thead><tr><th scope="col" /><th scope="col">Address</th><th scope="col">Then</th><th scope="col">Now</th><th scope="col">Set then by</th></tr></thead>
              <tbody>
                <tr v-for="r in rows" :key="r.address" :style="r.differs ? '' : 'opacity: 0.6'">
                  <td><input v-if="r.differs" type="checkbox" :checked="picked.has(r.address)" :aria-label="`Put back ${r.address}`" @change="pick(r.address)" /></td>
                  <td class="m">{{ r.address }}</td>
                  <td class="m">{{ show(r.value) }} <span class="dim" style="font-size: 11px">{{ ago(r.at) }}</span></td>
                  <td class="m">{{ r.held ? show(r.now) : 'not held' }}</td>
                  <td class="m">{{ r.writer }}</td>
                </tr>
              </tbody>
            </table>
          </div>
          <div v-if="allows('write') && differing.length" class="row" style="gap: 8px">
            <Confirm :label="`Put ${picked.size} back`" :confirm="`Set ${picked.size} values to what they were?`" :disabled="!picked.size" @yes="putBack" />
          </div>
        </template>
      </section>
    </template>
  </div>
</template>
