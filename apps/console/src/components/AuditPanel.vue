<script setup lang="ts">
// The audit log on People: who changed what through the console, with
// filters by person, action, time and text, saved as JSON Lines.
import { computed, ref, watch } from 'vue'
import { api } from '../lib/api'
import { did, kinds, type AuditBody } from '../lib/audit'
import { count, date } from '../lib/format'
import { usePoll } from '../lib/poll'

const WHEN = [
  { key: '', label: 'Any time', secs: 0 },
  { key: '1h', label: 'Last hour', secs: 3600 },
  { key: '24h', label: 'Last day', secs: 86400 },
  { key: '7d', label: 'Last week', secs: 7 * 86400 },
  { key: '30d', label: 'Last 30 days', secs: 30 * 86400 },
]

const actor = ref('')
const action = ref('')
const when = ref('')
const typed = ref('')
const find = ref('')

// The query for both the page and the export. A window is counted back
// from the moment it is asked.
function query(limit?: number): string {
  const q = new URLSearchParams()
  if (limit) q.set('limit', String(limit))
  if (actor.value) q.set('actor', actor.value)
  if (action.value) q.set('action', action.value)
  const secs = WHEN.find((w) => w.key === when.value)?.secs ?? 0
  if (secs) q.set('since', String(Math.floor(Date.now() / 1000) - secs))
  if (find.value) q.set('find', find.value)
  return q.toString()
}

const { data, error, reload } = usePoll(() => api.get<AuditBody>(`/audit?${query(200)}`), 10000)
watch([actor, action, when, find], () => void reload())
defineExpose({ reload })

const filtered = computed(() => !!(actor.value || action.value || when.value || find.value))
const exportHref = computed(() => `/api/audit/export?${query()}`)

function clear() {
  actor.value = ''
  action.value = ''
  when.value = ''
  typed.value = ''
  find.value = ''
}
</script>

<template>
  <section class="card stack" style="gap: 12px">
    <div class="row" style="justify-content: space-between; flex-wrap: wrap; gap: 8px">
      <span class="lbl">Audit log</span>
      <span v-if="data" class="pill" :class="data.intact ? 'ok' : 'bad'" :title="data.intact ? 'Each entry holds the hash of the one before it, and every one checks out' : undefined">
        {{ data.intact ? 'Chain intact' : `Edited or cut at entry ${data.broken_at}` }}
      </span>
    </div>

    <form class="row" style="gap: 10px; flex-wrap: wrap; align-items: flex-end" @submit.prevent="find = typed.trim()">
      <label class="stack" style="gap: 4px">
        <span class="lbl" style="font-size: 10px">Who</span>
        <select v-model="actor" class="in" style="min-width: 150px">
          <option value="">Everyone</option>
          <option v-for="a in data?.actors ?? []" :key="a" :value="a">{{ a }}</option>
        </select>
      </label>
      <label class="stack" style="gap: 4px">
        <span class="lbl" style="font-size: 10px">Did</span>
        <select v-model="action" class="in" style="min-width: 200px">
          <option value="">Anything</option>
          <option v-for="k in kinds(data?.actions ?? [])" :key="k.action" :value="k.action">{{ k.label }}</option>
        </select>
      </label>
      <label class="stack" style="gap: 4px">
        <span class="lbl" style="font-size: 10px">When</span>
        <select v-model="when" class="in">
          <option v-for="w in WHEN" :key="w.key" :value="w.key">{{ w.label }}</option>
        </select>
      </label>
      <label class="stack" style="gap: 4px; flex: 1 1 160px">
        <span class="lbl" style="font-size: 10px">Find in what, detail or address</span>
        <input v-model="typed" class="in" maxlength="200" placeholder="/lights, a key's label, an IP address" @blur="find = typed.trim()" />
      </label>
      <button v-if="filtered" type="button" class="btn" @click="clear">Show all</button>
      <a class="btn" :href="exportHref" download title="Every entry shown by these filters, oldest first, one JSON line each with the hashes that chain them">Save as JSON Lines</a>
    </form>

    <p v-if="error" class="banner bad" role="alert">{{ error }}</p>
    <span v-if="data" class="dim" style="font-size: 13px">
      <template v-if="filtered">{{ count(data.matching) }} of {{ count(data.total) }} entries match<template v-if="data.matching > data.entries.length">; the newest {{ data.entries.length }} are shown</template>.</template>
      <template v-else>{{ count(data.total) }} entries<template v-if="data.total > data.entries.length">; the newest {{ data.entries.length }} are shown</template>.</template>
    </span>

    <div class="scroll">
      <table class="t" style="min-width: 640px">
        <thead><tr><th scope="col">When</th><th scope="col">Who</th><th scope="col">Did</th><th scope="col">To</th><th scope="col">From</th></tr></thead>
        <tbody>
          <tr v-for="e in data?.entries ?? []" :key="e.hash">
            <td class="m dim" style="font-size: 12px">{{ date(e.at) }}</td>
            <td style="font-weight: 600">{{ e.actor }}</td>
            <td style="font-size: 13px" :title="e.action">{{ did(e.action) }}</td>
            <td class="m" style="font-size: 12px; white-space: normal; overflow-wrap: anywhere">{{ e.target }}<span v-if="e.detail" class="dim"> ({{ e.detail }})</span></td>
            <td class="m dim" style="font-size: 12px">{{ e.ip ?? '' }}</td>
          </tr>
        </tbody>
      </table>
      <div v-if="data && !data.entries.length" class="empty">{{ filtered ? 'Nothing matches these filters.' : 'Nothing has been done through the console yet.' }}</div>
    </div>
  </section>
</template>
