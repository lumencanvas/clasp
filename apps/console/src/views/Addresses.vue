<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, shallowRef, watch } from 'vue'
import { api, type Param } from '../lib/api'
import { ago, count, value } from '../lib/format'
import { app, can } from '../lib/session'

const LIMIT = 2000
const prefix = ref('')
const filter = ref('')
const params = shallowRef<Param[]>([])
const total = ref(0)
const error = ref('')
const loading = ref(false)

const address = ref('')
const draft = ref('')
const saveError = ref('')
const saved = ref('')

async function load() {
  loading.value = true
  try {
    const pattern = prefix.value ? `${prefix.value}/**` : '/**'
    const body = await api.get<{ params: Param[]; total: number }>(`/params?pattern=${encodeURIComponent(pattern)}&limit=${LIMIT}`)
    params.value = body.params
    total.value = body.total
    error.value = ''
  } catch (e) {
    error.value = (e as Error).message
  } finally {
    loading.value = false
  }
}

watch(prefix, load, { immediate: true })

// Keep the values current while the page is open and visible.
let timer: number | undefined
onMounted(() => {
  timer = window.setInterval(() => {
    if (document.visibilityState === 'visible' && !loading.value) void load()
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
  draft.value = JSON.stringify(p.value)
  saved.value = ''
  saveError.value = ''
}

async function save() {
  saveError.value = ''
  saved.value = ''
  let parsed: unknown
  try {
    parsed = JSON.parse(draft.value)
  } catch {
    parsed = draft.value
  }
  try {
    const result = await api.post<{ revision: number }>('/params', { address: address.value.trim(), value: parsed })
    saved.value = `Set. Revision ${result.revision}; every subscriber received it.`
    await load()
  } catch (e) {
    saveError.value = (e as Error).message
  }
}
</script>

<template>
  <div class="page">
    <div class="page-head">
      <div class="intro">
        <h1 class="h" style="font-size: 34px">Address space</h1>
        <span>Every value the server holds, by address: what a client joining now would receive. Refreshes every few seconds.</span>
      </div>
      <button class="btn" :disabled="loading" @click="load">{{ loading ? 'Loading...' : 'Refresh' }}</button>
    </div>

    <p v-if="error" class="banner bad" role="alert">{{ error }}</p>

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
              <tr v-for="p in rows" :key="p.address" class="pick" tabindex="0" @click="pick(p)" @keydown.enter="pick(p)">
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

      <form v-if="can('operator')" class="card stack" style="flex: 1 1 280px; gap: 12px" @submit.prevent="save">
        <span class="lbl">Set a value</span>
        <label class="field">
          <span class="lbl">Address</span>
          <input v-model="address" class="in" placeholder="/stage/dimmer" required spellcheck="false" />
        </label>
        <label class="field">
          <span class="lbl">Value, as JSON</span>
          <textarea v-model="draft" class="in" placeholder="0.5" required spellcheck="false" />
        </label>
        <span class="dim" style="font-size: 13px">Goes to every subscriber, like any client's write, and is recorded in the audit log under your name.</span>
        <p v-if="saveError" class="error" role="alert" style="margin: 0">{{ saveError }}</p>
        <p v-if="saved" role="status" style="margin: 0; color: var(--ok); font-weight: 600">{{ saved }}</p>
        <button class="btn p" type="submit">Set</button>
      </form>
    </div>
  </div>
</template>
