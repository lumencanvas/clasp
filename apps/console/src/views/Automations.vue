<script setup lang="ts">
// What the relay does on its own: rules (when this, do that), patches (one
// control drives another address) and the lenses it loaded. Rule changes
// are live at once and kept in the rules file the relay started with.
import { computed, ref } from 'vue'
import Confirm from '../components/Confirm.vue'
import Icon from '../components/Icon.vue'
import PatchForm from '../components/PatchForm.vue'
import RuleForm from '../components/RuleForm.vue'
import { api } from '../lib/api'
import { count, duration } from '../lib/format'
import { usePoll } from '../lib/poll'
import { blank, sentence, type Rule, type RuleRow } from '../lib/rules'
import { allows, has } from '../lib/session'

interface Row extends RuleRow { fired: number; last_fired: number | null }
interface Lens { pattern: string; module: string; settings: string[] }

const { data, error, reload } = usePoll(() => api.get<{ available: boolean; file: string | null; rules: Row[] }>('/rules'), 5000)
const lenses = usePoll(() => api.get<Lens[]>('/lenses'), 60000)

const editing = ref<{ rule: Rule; isNew: boolean } | null>(null)
const patching = ref(false)
const saveError = ref('')
const note = ref('')
const failed = ref('')
const filter = ref('')

const rows = computed(() => {
  const q = filter.value.trim().toLowerCase()
  const all = data.value?.rules ?? []
  return q ? all.filter((r) => r.id.toLowerCase().includes(q) || sentence(r.rule).toLowerCase().includes(q)) : all
})
const taken = computed(() => (data.value?.rules ?? []).map((r) => r.id))
const mayEdit = computed(() => allows('edit_rules'))

function open(rule: Rule | null) {
  patching.value = false
  saveError.value = ''
  editing.value = rule ? { rule: JSON.parse(JSON.stringify(rule)), isNew: false } : { rule: blank(), isNew: true }
}

async function save(rule: Rule) {
  saveError.value = ''
  failed.value = ''
  if (editing.value?.isNew && taken.value.includes(rule.id)) {
    saveError.value = `There is already a rule ${rule.id}. Pick another id, or edit that one.`
    return
  }
  try {
    const saved = await api.post<RuleRow>('/rules', rule)
    editing.value = null
    patching.value = false
    note.value = `Saved ${saved.id}. It is live now${data.value?.file ? ' and kept in the rules file' : ''}.`
    await reload()
  } catch (e) {
    saveError.value = (e as Error).message
  }
}

async function setEnabled(row: Row, enabled: boolean) {
  note.value = ''
  failed.value = ''
  try {
    await api.post(`/rules/${encodeURIComponent(row.id)}/enabled`, { enabled })
  } catch (e) {
    failed.value = (e as Error).message
  }
  await reload()
}

async function remove(row: Row) {
  note.value = ''
  failed.value = ''
  try {
    await api.del(`/rules/${encodeURIComponent(row.id)}`)
    if (editing.value?.rule.id === row.id) editing.value = null
    note.value = `Removed ${row.id}.`
  } catch (e) {
    failed.value = (e as Error).message
  }
  await reload()
}

function fired(row: Row): string {
  if (!row.fired) return 'Has not fired since it was added or changed'
  const last = row.last_fired === null ? '' : `, last ${row.last_fired < 2 ? 'just now' : `${duration(Math.round(row.last_fired))} ago`}`
  return `Fired ${count(row.fired)} time${row.fired === 1 ? '' : 's'}${last}`
}

function download() {
  const text = JSON.stringify({ rules: (data.value?.rules ?? []).map((r) => r.rule) }, null, 2) + '\n'
  const a = document.createElement('a')
  a.href = URL.createObjectURL(new Blob([text], { type: 'application/json' }))
  a.download = 'rules.json'
  a.click()
  URL.revokeObjectURL(a.href)
}
</script>

<template>
  <div class="page">
    <div class="page-head">
      <div class="intro">
        <h1 class="h" style="font-size: 34px">Automations</h1>
        <span>What the relay does on its own: when something happens, it sets or publishes something else.</span>
      </div>
    </div>

    <p v-if="error" class="error">{{ error }}</p>

    <div v-if="data && !data.available" class="banner warn">
      <Icon name="alert" />
      <div class="stack" style="gap: 4px">
        <b>This relay runs no rules.</b>
        <span>Start it with <code>--rules rules.json</code>. A file holding <code>{"rules": []}</code> is enough: rules made here are then live at once and kept in it.</span>
        <RouterLink to="/settings?flag=--rules">See the setting</RouterLink>
      </div>
    </div>

    <template v-else-if="data">
      <div v-if="!data.file" class="banner warn">
        <Icon name="alert" />
        <span>Changes here are live, but this relay names no rules file, so they last only until it restarts.</span>
      </div>
      <p v-else class="dim m" style="margin: 0; font-size: 12px">Kept in {{ data.file }}</p>

      <div class="row" style="gap: 8px">
        <button v-if="mayEdit" class="btn p" @click="open(null)">New rule</button>
        <button v-if="mayEdit" class="btn" @click="(patching = true), (editing = null), (saveError = '')">New patch</button>
        <input v-model="filter" class="in" style="flex: 1 1 200px; max-width: 320px" placeholder="Find a rule" aria-label="Find a rule" />
        <button class="btn" :disabled="!data.rules.length" @click="download">Download rules file</button>
      </div>
      <p v-if="failed" class="banner bad" role="alert">{{ failed }}</p>
      <p v-if="note" class="banner ok" role="status">{{ note }}</p>
      <p v-if="saveError" class="error">{{ saveError }}</p>

      <PatchForm v-if="patching" :taken="taken" @save="save" @cancel="patching = false" />
      <RuleForm v-if="editing" :rule="editing.rule" :is-new="editing.isNew" @save="save" @cancel="editing = null" />

      <div v-if="!data.rules.length && !editing && !patching" class="card stack" style="gap: 8px">
        <b>No rules yet.</b>
        <span class="dim">A rule watches addresses and acts: "when /sensors/temp goes over 30, set /alarm to true". A patch is the simple case: one fader drives one light.</span>
      </div>

      <ul class="list" style="list-style: none; margin: 0; padding: 0">
        <li v-for="row in rows" :key="row.id" class="card stack" style="gap: 6px; margin-bottom: 10px" :style="row.rule.enabled === false ? 'opacity: 0.7' : ''">
          <div class="row" style="gap: 10px; justify-content: space-between">
            <div class="row" style="gap: 8px">
              <span class="pill" :class="row.rule.enabled === false ? '' : 'ok'">{{ row.rule.enabled === false ? 'Off' : 'On' }}</span>
              <b class="m">{{ row.id }}</b>
              <span v-if="row.rule.name && row.rule.name !== row.id" class="dim">{{ row.rule.name }}</span>
            </div>
            <div v-if="mayEdit" class="row" style="gap: 6px">
              <button class="btn sm" @click="setEnabled(row, row.rule.enabled === false)">{{ row.rule.enabled === false ? 'Turn on' : 'Turn off' }}</button>
              <button class="btn sm" @click="open(row.rule)">Edit</button>
              <Confirm small danger label="Remove" :confirm="`Remove ${row.id}?`" @yes="remove(row)" />
            </div>
          </div>
          <span>{{ sentence(row.rule) }}</span>
          <span class="dim" style="font-size: 12px">{{ fired(row) }}</span>
          <span v-for="n in row.notes" :key="n" class="row warnline" style="gap: 6px; font-size: 12px"><Icon name="alert" /> {{ n }}</span>
        </li>
      </ul>
      <p v-if="data.rules.length && !rows.length" class="dim">No rule matches "{{ filter }}".</p>
    </template>

    <section class="card stack" style="gap: 8px">
      <span class="lbl">Lenses</span>
      <p class="dim" style="margin: 0">WebAssembly transforms on every write. The first lens whose pattern matches a write reshapes its value. Lenses load at start from <code>--lenses</code>.</p>
      <p v-if="!has('lenses')" class="dim">This relay loaded none.</p>
      <table v-else-if="lenses.data.value?.length" class="t">
        <thead><tr><th>Order</th><th>Addresses</th><th>Module</th><th>Settings</th></tr></thead>
        <tbody>
          <tr v-for="(l, i) in lenses.data.value" :key="i">
            <td>{{ i + 1 }}</td>
            <td class="m">{{ l.pattern }}</td>
            <td class="m">{{ l.module }}</td>
            <td class="dim">{{ l.settings.length ? l.settings.join(', ') : 'none' }}</td>
          </tr>
        </tbody>
      </table>
    </section>
  </div>
</template>

<style scoped>
.warnline { color: var(--warn, inherit); }
</style>
