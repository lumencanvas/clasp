<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, shallowRef, watch } from 'vue'
import { useRoute } from 'vue-router'
import ValueDetail from '../components/ValueDetail.vue'
import { api, type Param } from '../lib/api'
import { ago, count, value } from '../lib/format'
import { allows, app } from '../lib/session'

const LIMIT = 2000
const route = useRoute()
// Opened on one address (from search): show its parent, select it.
const opened = typeof route.query.at === 'string' ? route.query.at : ''
// Or on a part of the address space (from the Bridges page).
const prefix = ref(typeof route.query.prefix === 'string' ? route.query.prefix : opened ? opened.slice(0, opened.lastIndexOf('/')) : '')
const filter = ref('')
const params = shallowRef<Param[]>([])
const total = ref(0)
const error = ref('')
const loading = ref(false)

const address = ref(opened)
const view = ref<'values' | 'patterns'>('values')
const fresh = ref('')
// The address open on the right, looked up on its own when it is past the
// values loaded for the list.
const alone = shallowRef<Param | null>(null)
const picked = computed(
  () => params.value.find((p) => p.address === address.value) ?? (alone.value?.address === address.value ? alone.value : null),
)
async function loadAlone(at: string) {
  try {
    const body = await api.get<{ params: Param[] }>(`/params?pattern=${encodeURIComponent(at)}&limit=1`)
    if (address.value === at) alone.value = body.params[0] ?? null
  } catch {
    if (address.value === at) alone.value = null
  }
}

const patterns = shallowRef<{ pattern: string; holders: number }[]>([])
const patternTotal = ref(0)
async function loadPatterns() {
  try {
    const body = await api.get<{ patterns: { pattern: string; holders: number }[]; total: number }>('/patterns')
    patterns.value = body.patterns
    patternTotal.value = body.total
  } catch (e) {
    error.value = (e as Error).message
  }
}
watch(view, (v) => v === 'patterns' && loadPatterns())

// Only the newest request's answer is shown: a poll that was out when the
// prefix changed is dropped when it lands.
let asked = 0
async function load() {
  const mine = ++asked
  loading.value = true
  try {
    const pattern = prefix.value ? `${prefix.value}/**` : '/**'
    const body = await api.get<{ params: Param[]; total: number }>(`/params?pattern=${encodeURIComponent(pattern)}&limit=${LIMIT}`)
    if (mine !== asked) return
    params.value = body.params
    total.value = body.total
    error.value = ''
    const at = address.value
    if (at && !body.params.some((p) => p.address === at)) void loadAlone(at)
  } catch (e) {
    if (mine === asked) error.value = (e as Error).message
  } finally {
    if (mine === asked) loading.value = false
  }
}

watch(prefix, load, { immediate: true })

// Keep the values current while the page is open and visible.
let timer: number | undefined
onMounted(() => {
  timer = window.setInterval(() => {
    if (document.visibilityState !== 'visible' || loading.value) return
    if (view.value === 'patterns') void loadPatterns()
    else void load()
  }, 3000)
})
onUnmounted(() => window.clearInterval(timer))

const crumbs = computed(() => {
  const parts = prefix.value.split('/').filter(Boolean)
  return parts.map((part, i) => ({ part, path: `/${parts.slice(0, i + 1).join('/')}` }))
})

/** The next level down, with how many values each holds. */
const folders = computed(() => {
  const depth = prefix.value.split('/').filter(Boolean).length
  const counts = new Map<string, number>()
  for (const p of params.value) {
    const parts = p.address.split('/').filter(Boolean)
    if (parts.length > depth + 1) counts.set(parts[depth], (counts.get(parts[depth]) ?? 0) + 1)
  }
  return [...counts].sort((a, b) => a[0].localeCompare(b[0]))
})

const rows = computed(() => {
  const q = filter.value.trim().toLowerCase()
  return params.value.filter((p) => !q || p.address.toLowerCase().includes(q) || p.writer.toLowerCase().includes(q))
})

function pick(p: Param) {
  address.value = p.address
}

watch(address, (at) => {
  if (at && !params.value.some((p) => p.address === at)) void loadAlone(at)
}, { immediate: true })

function openFresh() {
  const a = fresh.value.trim()
  if (!a) return
  address.value = a.startsWith('/') ? a : `/${a}`
  fresh.value = ''
}

function exportJson() {
  const body = { exported_at: new Date().toISOString(), pattern: prefix.value ? `${prefix.value}/**` : '/**', total: total.value, params: params.value }
  const blob = new Blob([JSON.stringify(body, null, 2) + '\n'], { type: 'application/json' })
  const a = document.createElement('a')
  a.href = URL.createObjectURL(blob)
  a.download = `values${prefix.value.replace(/\//g, '-') || '-all'}.json`
  a.click()
  URL.revokeObjectURL(a.href)
}
</script>

<template>
  <div class="page">
    <div class="page-head">
      <div class="intro">
        <h1 class="h" style="font-size: 34px">Address space</h1>
        <span>Every value the server holds, by address: what a client joining now would receive. Refreshes every few seconds.</span>
      </div>
      <div class="row" style="gap: 8px">
        <div class="seg" role="group" aria-label="What to show">
          <button class="btn" type="button" :aria-pressed="view === 'values'" @click="view = 'values'">Values</button>
          <button class="btn" type="button" :aria-pressed="view === 'patterns'" @click="view = 'patterns'">Subscriptions</button>
        </div>
        <button v-if="view === 'values' && allows('export') && params.length" class="btn" type="button" @click="exportJson">Download JSON</button>
      </div>
    </div>

    <p v-if="error" class="banner bad" role="alert">{{ error }}</p>

    <section v-if="view === 'patterns'" class="card stack">
      <span class="lbl">What clients listen to</span>
      <span class="dim" style="font-size: 13px">Every subscription pattern held now, most held first. {{ count(patternTotal) }} different patterns.</span>
      <table class="t">
        <thead><tr><th scope="col">Pattern</th><th scope="col">Held by</th></tr></thead>
        <tbody>
          <tr v-for="p in patterns" :key="p.pattern"><td class="m" style="font-size: 12px">{{ p.pattern }}</td><td class="m">{{ count(p.holders) }}</td></tr>
        </tbody>
      </table>
      <div v-if="!patterns.length" class="empty">No client is subscribed to anything.</div>
    </section>

    <div v-if="view === 'values' && !loading && total === 0 && !prefix" class="card stack">
      <span class="lbl">No values yet</span>
      <span>A value appears here the first time a client sets it. Clients that join later receive every value held here.</span>
      <div class="row" style="gap: 8px"><RouterLink class="btn p" to="/connect">Connect something</RouterLink></div>
    </div>

    <template v-if="view === 'values'">
    <nav class="row m" aria-label="Where you are" style="gap: 4px; font-size: 13px">
      <button class="btn sm" @click="prefix = ''">/</button>
      <template v-for="c in crumbs" :key="c.path">
        <span class="dim">/</span>
        <button class="btn sm" @click="prefix = c.path">{{ c.part }}</button>
      </template>
      <span class="dim" style="margin-left: 8px">{{ count(total) }} values{{ total > params.length ? `, first ${count(params.length)} shown` : '' }}</span>
    </nav>

    <div class="row" style="align-items: flex-start; gap: 16px">
      <div v-if="folders.length" class="card stack" style="flex: 0 1 220px; padding: 10px; gap: 2px">
        <span class="lbl" style="padding: 4px 6px">Inside</span>
        <button v-for="[name, n] in folders" :key="name" class="btn sm" style="justify-content: space-between; border-color: transparent; text-transform: none" @click="prefix = `${prefix}/${name}`">
          <span>{{ name }}/</span><span class="dim">{{ n }}</span>
        </button>
      </div>

      <div class="stack" style="flex: 3 1 520px; min-width: 0; gap: 10px">
        <input v-model="filter" class="in" placeholder="Filter by address or writer" aria-label="Filter values" />
        <div class="card scroll" style="padding: 0; max-height: 62vh">
          <table class="t" style="min-width: 600px">
            <thead>
              <tr>
                <th scope="col">Address</th>
                <th scope="col">Value</th>
                <th scope="col">Written</th>
                <th v-if="app.advanced" scope="col">Writer</th>
                <th v-if="app.advanced" scope="col">Rev</th>
              </tr>
            </thead>
            <tbody>
              <tr v-for="p in rows" :key="p.address" class="pick" :aria-selected="address === p.address" tabindex="0" @click="pick(p)" @keydown.enter="pick(p)">
                <td class="m" style="font-size: 12px">{{ p.address }}<span v-if="p.lock_holder" class="pill warn" style="margin-left: 6px">locked</span></td>
                <td class="m" style="font-size: 12px; max-width: 340px; overflow: hidden; text-overflow: ellipsis">{{ value(p.value) }}</td>
                <td class="m dim" style="font-size: 12px">{{ p.written_at ? ago(p.written_at) : '' }}</td>
                <td v-if="app.advanced" class="m dim" style="font-size: 12px">{{ p.writer }}</td>
                <td v-if="app.advanced" class="m dim" style="font-size: 12px">{{ p.revision }}</td>
              </tr>
            </tbody>
          </table>
          <div v-if="!rows.length && !loading" class="empty">{{ params.length ? 'Nothing matches the filter.' : 'No values here yet.' }}</div>
        </div>
      </div>

      <div class="stack" style="flex: 1 1 320px; min-width: 280px; gap: 12px">
        <ValueDetail v-if="address" :address="address" :param="picked" @close="address = ''" @changed="load" />
        <form v-else-if="allows('write')" class="card stack" style="gap: 10px" @submit.prevent="openFresh">
          <span class="lbl">Set a new value</span>
          <label class="field">
            <span class="lbl">Address</span>
            <input v-model="fresh" class="in" placeholder="/stage/dimmer" required spellcheck="false" />
          </label>
          <button class="btn" type="submit">Open</button>
          <span class="dim" style="font-size: 12px">Or pick a value in the list to see who listens to it and who may change it.</span>
        </form>
      </div>
    </div>
    </template>
  </div>
</template>
