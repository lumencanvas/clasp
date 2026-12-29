<script setup lang="ts">
// One address: its value and where it came from, who hears it, who may
// change it, and (for operators) setting or clearing it.
import { computed, ref, shallowRef, watch } from 'vue'
import Confirm from './Confirm.vue'
import Spark from './Spark.vue'
import { api, type Param } from '../lib/api'
import { ago, date, value as show } from '../lib/format'
import { allows } from '../lib/session'

const props = defineProps<{ address: string; param: Param | null }>()
const emit = defineEmits<{ close: []; changed: [] }>()

interface Who {
  listeners: { id: string; name: string; pattern: string }[]
  listeners_total: number
  open: boolean
  writers: { id: string; name: string }[]
  writers_total: number
  rules: { id: string; name: string }[]
}
const who = shallowRef<Who | null>(null)
const whoError = ref('')
async function loadWho() {
  try {
    who.value = await api.get<Who>(`/params/who?address=${encodeURIComponent(props.address)}`)
    whoError.value = ''
  } catch (e) {
    who.value = null
    whoError.value = (e as Error).message
  }
}

// What this page has seen of the value since it was opened: one point a
// revision, as the list refreshes.
const seen = shallowRef<{ revision: number; value: unknown; at: number }[]>([])
watch(
  () => props.address,
  () => {
    seen.value = []
    draft.value = props.param ? JSON.stringify(props.param.value) : ''
    note.value = ''
    error.value = ''
    void loadWho()
  },
  { immediate: true },
)
// A value that arrives after the panel opened (looked up on its own) fills
// the draft, if nothing was typed yet.
watch(
  () => props.param,
  (p, was) => {
    if (p && !was && draft.value === '') draft.value = JSON.stringify(p.value)
  },
)
watch(
  () => props.param?.revision,
  () => {
    const p = props.param
    if (!p) return
    const last = seen.value[seen.value.length - 1]
    if (!last || last.revision !== p.revision) seen.value = [...seen.value, { revision: p.revision, value: p.value, at: Date.now() }].slice(-120)
  },
  { immediate: true },
)
const numbers = computed(() => seen.value.map((s) => s.value).filter((v): v is number => typeof v === 'number'))

const kind = computed(() => {
  const v = props.param?.value
  if (v === null || v === undefined) return 'null'
  if (Array.isArray(v)) return 'list'
  return typeof v === 'object' ? 'map' : typeof v
})
const writerIsClient = computed(() => {
  const w = props.param?.writer ?? ''
  return w && !w.includes(':')
})

const draft = ref('')
const note = ref('')
const error = ref('')
async function write(v: unknown, done: string) {
  error.value = ''
  note.value = ''
  try {
    const r = await api.post<{ revision: number }>('/params', { address: props.address, value: v })
    note.value = `${done} Revision ${r.revision}; sent to its subscribers.`
    emit('changed')
  } catch (e) {
    error.value = (e as Error).message
  }
}
function save() {
  let parsed: unknown
  try {
    parsed = JSON.parse(draft.value)
  } catch {
    parsed = draft.value
  }
  void write(parsed, 'Set.')
}
</script>

<template>
  <aside class="card stack" style="gap: 14px; box-shadow: 4px 4px 0 var(--sh)">
    <div class="row" style="justify-content: space-between">
      <span class="lbl">Value</span>
      <button class="btn sm" type="button" @click="emit('close')">Close</button>
    </div>
    <span class="m" style="font-weight: 700; word-break: break-all">{{ address }}</span>

    <template v-if="param">
      <pre class="m val">{{ JSON.stringify(param.value, null, 2) }}</pre>
      <div class="facts">
        <div class="stack"><span class="lbl">Type</span><span class="m">{{ kind }}</span></div>
        <div class="stack"><span class="lbl">Revision</span><span class="m">{{ param.revision }}</span></div>
        <div class="stack"><span class="lbl">Written</span><span class="m" :title="param.written_at ? date(param.written_at / 1000) : ''">{{ param.written_at ? ago(param.written_at) : 'unknown' }}</span></div>
        <div class="stack">
          <span class="lbl">By</span>
          <RouterLink v-if="writerIsClient" class="m" :to="`/clients?id=${encodeURIComponent(param.writer)}`">{{ param.writer }}</RouterLink>
          <span v-else class="m">{{ param.writer || 'unknown' }}</span>
        </div>
        <div v-if="param.lock_holder" class="stack" style="grid-column: span 2">
          <span class="lbl">Locked by</span>
          <RouterLink class="m" :to="`/clients?id=${encodeURIComponent(param.lock_holder)}`">{{ param.lock_holder }}</RouterLink>
        </div>
      </div>
      <div v-if="seen.length > 1" class="stack" style="gap: 4px">
        <span class="lbl">Seen since you opened it</span>
        <Spark v-if="numbers.length > 1" :values="numbers" :label="`${address} since you opened it`" />
        <span class="dim" style="font-size: 12px">{{ seen.length }} revisions{{ ago(seen[0].at) === 'just now' ? ' just now' : ` in ${ago(seen[0].at).replace(' ago', '')}` }}. Changes between refreshes are not shown.</span>
      </div>
    </template>
    <span v-else class="dim">Nothing is held here. Setting it creates it.</span>

    <div class="stack" style="gap: 6px">
      <span class="lbl">Who is listening</span>
      <p v-if="whoError" class="error" style="margin: 0">{{ whoError }}</p>
      <span v-if="who && !who.listeners_total" class="dim">No client is subscribed to it.</span>
      <div v-for="l in who?.listeners ?? []" :key="l.id" class="row" style="gap: 8px; font-size: 13px">
        <RouterLink :to="`/clients?id=${encodeURIComponent(l.id)}`">{{ l.name || l.id }}</RouterLink>
        <code>{{ l.pattern }}</code>
      </div>
      <span v-if="who && who.listeners_total > who.listeners.length" class="dim" style="font-size: 12px">and {{ who.listeners_total - who.listeners.length }} more</span>
    </div>

    <div class="stack" style="gap: 6px">
      <span class="lbl">Who may change it</span>
      <span v-if="who?.open" class="pill warn" style="align-self: flex-start">Any client: this server checks no tokens</span>
      <template v-else-if="who">
        <span v-if="!who.writers_total" class="dim">No connected client holds a scope that writes it.</span>
        <div v-for="w in who.writers" :key="w.id" style="font-size: 13px">
          <RouterLink :to="`/clients?id=${encodeURIComponent(w.id)}`">{{ w.name || w.id }}</RouterLink>
        </div>
        <span v-if="who.writers_total > who.writers.length" class="dim" style="font-size: 12px">and {{ who.writers_total - who.writers.length }} more</span>
      </template>
      <div v-for="r in who?.rules ?? []" :key="r.id" class="row" style="gap: 6px; font-size: 13px"><span class="pill teal">rule</span>{{ r.name || r.id }}</div>
      <span class="dim" style="font-size: 12px">Connected clients only. People in the console with the operator role can set it too.</span>
    </div>

    <form v-if="allows('write')" class="stack" style="gap: 10px; border-top: 1.5px solid var(--line); padding-top: 14px" @submit.prevent="save">
      <label class="field">
        <span class="lbl">New value, as JSON</span>
        <textarea v-model="draft" class="in" placeholder="0.5" required spellcheck="false" />
      </label>
      <p v-if="error" class="error" role="alert" style="margin: 0">{{ error }}</p>
      <p v-if="note" role="status" style="margin: 0; color: var(--ok); font-weight: 600">{{ note }}</p>
      <div class="row" style="gap: 8px">
        <button class="btn p" type="submit">Set</button>
        <Confirm v-if="param && param.value !== null" label="Clear" confirm="Set it to null" @yes="write(null, 'Cleared.')" />
      </div>
      <span class="dim" style="font-size: 12px">Goes to every subscriber like any client's write, and is in the audit log under your name. Clear sets it to null: CLASP has no delete, so the address stays with an empty value.</span>
    </form>
  </aside>
</template>

<style scoped>
.val { margin: 0; padding: 10px; background: var(--warm); border: 1.5px solid var(--line); font-size: 12px; max-height: 220px; overflow: auto; white-space: pre-wrap; word-break: break-all; }
.facts { display: grid; grid-template-columns: 1fr 1fr; gap: 10px; }
.facts .stack { gap: 2px; }
</style>
