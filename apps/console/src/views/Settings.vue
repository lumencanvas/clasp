<script setup lang="ts">
// How this relay runs, and, for an admin, changing it: every setting,
// checked by the relay's own parser, applied by restarting the relay, and
// put back by itself when it does not start or is not kept.
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { useRoute } from 'vue-router'
import ChangesTray from '../components/ChangesTray.vue'
import Confirm from '../components/Confirm.vue'
import LiveSettings from '../components/LiveSettings.vue'
import RestartWait from '../components/RestartWait.vue'
import SettingRow from '../components/SettingRow.vue'
import { api, type HostInfo } from '../lib/api'
import type { Change, ConfigBody, ConfigSetting, Outcome } from '../lib/config'
import { date } from '../lib/format'
import { usePoll } from '../lib/poll'
import { allows, app } from '../lib/session'

const { data, error, reload: reloadHost } = usePoll(() => api.get<HostInfo>('/host'), 15000)
const config = ref<ConfigBody | null>(null)
const configError = ref('')
const changes = ref<Record<string, Change>>({})
const query = ref('')
const onlyChanged = ref(false)
const restarting = ref<{ before: number; why: string; moved: string | null } | null>(null)
const note = ref('')
const failed = ref('')
const now = ref(Date.now())

async function loadConfig() {
  try {
    config.value = await api.get<ConfigBody>('/config')
    configError.value = ''
  } catch (e) {
    configError.value = (e as Error).message
  }
}

let ticker: number | undefined
onMounted(() => {
  void loadConfig()
  ticker = window.setInterval(() => (now.value = Date.now()), 1000)
})
onBeforeUnmount(() => window.clearInterval(ticker))

const view = computed(() => config.value?.view ?? null)
const mayChange = computed(() => allows('configure') && !!view.value && !view.value.trial)

// While a change is tried, ask again: it settles, waits to be kept, or
// goes back. No answer then means the relay is restarting to go back.
let trialPoll: number | undefined
async function checkTrial() {
  if (restarting.value) return
  try {
    config.value = await api.get<ConfigBody>('/config')
  } catch {
    waitFor('Going back to the settings before')
  }
}
watch(() => !!view.value?.trial?.running, (open) => {
  window.clearInterval(trialPoll)
  if (open) trialPoll = window.setInterval(() => void checkTrial(), 2000)
}, { immediate: true })
onBeforeUnmount(() => window.clearInterval(trialPoll))

// Opened on one setting (from search): bring it into view and mark it.
const focus = typeof useRoute().query.flag === 'string' ? (useRoute().query.flag as string) : ''
watch(view, async (v) => {
  if (!focus || !v) return
  await nextTick()
  document.getElementById(`setting-${focus}`)?.scrollIntoView({ block: 'center' })
}, { once: true })

const sections = computed(() => {
  // "allowed host" finds --console-allowed-host.
  const words = (t: string) => t.toLowerCase().replace(/[-_]+/g, ' ').trim()
  const q = words(query.value)
  const groups = new Map<string, ConfigSetting[]>()
  for (const s of view.value?.settings ?? []) {
    if (onlyChanged.value && s.source === 'default' && !changes.value[s.flag]) continue
    if (q && ![s.label, s.flag, s.help, s.env ?? ''].some((t) => words(t).includes(q))) continue
    groups.set(s.section, [...(groups.get(s.section) ?? []), s])
  }
  return [...groups]
})

function edit(flag: string, change: Change | undefined) {
  const next = { ...changes.value }
  if (change === undefined) delete next[flag]
  else next[flag] = change
  changes.value = next
}

const keepLeft = computed(() => {
  const by = view.value?.trial?.keep_by
  return by ? Math.max(0, by - Math.floor(now.value / 1000)) : null
})
const clock = (s: number) => `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`
const labelOf = (flag: string) => view.value?.settings.find((s) => s.flag === flag)?.label || flag

function waitFor(why: string, moved: string | null = null) {
  if (view.value) restarting.value = { before: view.value.started_at, why, moved }
}

function applied(outcome: Outcome & { keep_within: number | null }) {
  // The console moving: this page cannot follow it there.
  const bind = changes.value['--console-bind']
  const moved = bind && bind !== 'reset' && typeof bind.set === 'string' ? bind.set : null
  changes.value = {}
  note.value = outcome.note ?? ''
  if (outcome.restarting) waitFor('Restarting the relay on the change', moved)
  else void loadConfig()
}

function back(body: ConfigBody) {
  restarting.value = null
  config.value = body
  // Its listeners may have changed with it.
  void reloadHost()
}

async function keep() {
  failed.value = ''
  try {
    await api.post('/config/keep', {})
    note.value = 'Kept. These are the settings in force now.'
    await loadConfig()
  } catch (e) {
    failed.value = (e as Error).message
  }
}

async function call(path: string, why: string, done = '') {
  failed.value = ''
  try {
    const outcome = await api.post<Outcome>(path, {})
    note.value = outcome.note ?? done
    if (outcome.restarting) waitFor(why)
    else await loadConfig()
  } catch (e) {
    failed.value = (e as Error).message
  }
}

const features = computed(() => (data.value?.features ?? []).filter((f) => app.advanced || f.compiled))
</script>

<template>
  <div class="page">
    <div class="page-head">
      <div class="intro">
        <h1 class="h" style="font-size: 34px">Settings</h1>
        <span>How this relay runs: its ways in, what it was built with, and every setting.<template v-if="allows('configure') && config?.editable"> Change any of them here: the relay checks the change first, restarts on it, and goes back by itself if it does not start.</template></span>
      </div>
      <Confirm v-if="allows('configure') && view?.can_restart" label="Restart the relay" confirm="Restart now" cancel="Cancel" @yes="call('/restart', 'Restarting the relay')" />
    </div>

    <p v-if="error && !restarting" class="banner bad" role="alert">{{ error }}</p>
    <p v-if="failed" class="banner bad" role="alert">{{ failed }}</p>
    <p v-if="note" class="banner ok" role="status">{{ note }}</p>

    <template v-if="view">
      <div v-if="view.trial?.running && keepLeft !== null" class="banner warn" role="alert">
        <div class="stack" style="gap: 6px; flex: 1">
          <span><strong>Keep this change?</strong> {{ view.trial.by }} changed {{ view.trial.changed.map(labelOf).join(', ') }}. It goes back in <span class="m">{{ clock(keepLeft) }}</span> unless it is kept.</span>
          <div class="row" style="gap: 8px">
            <button v-if="allows('configure')" class="btn p" @click="keep">Keep it</button>
            <button v-if="allows('configure')" class="btn" @click="call('/config/undo', 'Going back to the settings before', 'Undone. The relay is on the settings before the change.')">Undo now</button>
          </div>
        </div>
      </div>
      <div v-else-if="view.trial && !view.trial.running" class="banner info">
        <div class="stack" style="gap: 6px; flex: 1">
          <span><strong>A change is waiting.</strong> {{ view.trial.by }} changed {{ view.trial.changed.map(labelOf).join(', ') }}. It applies when the relay restarts.</span>
          <button v-if="allows('configure')" class="btn sm" style="align-self: flex-start" @click="call('/config/undo', 'Dropping the change')">Drop it</button>
        </div>
      </div>
      <div v-else-if="view.trial?.running" class="banner info" role="status">
        <span><strong>Trying the change.</strong> {{ view.trial.by }} changed {{ view.trial.changed.map(labelOf).join(', ') }}. It is in force once the relay has run on it for a few seconds; if the relay stops before then, it goes back by itself.</span>
      </div>
      <div v-if="view.failed && !view.trial" class="banner bad">
        <span><strong>The last change went back</strong> ({{ view.failed.changed.map(labelOf).join(', ') }}, by {{ view.failed.by }}, {{ date(view.failed.at) }}): {{ view.failed.error }}. The relay is on the settings before it.</span>
      </div>
      <div v-if="view.safe_mode" class="banner warn">
        <span><strong>Safe mode.</strong> The relay started on its command line alone. Changes made here are saved and apply once it starts without <code>--console-safe-mode</code>.</span>
      </div>
      <div v-for="n in view.notes" :key="n" class="banner warn" role="alert"><span>{{ n }}</span></div>
    </template>
    <div v-else-if="config && !config.editable" class="banner info">
      <span>This program's settings are set where it is started. They are shown here; change them there.</span>
    </div>
    <p v-if="configError" class="banner bad" role="alert">{{ configError }}</p>

    <template v-if="data">
      <div v-for="n in data.notes" :key="n.title" class="banner" :class="n.level === 'warn' ? 'warn' : 'info'">
        <div class="stack" style="gap: 2px">
          <span style="font-weight: 700">{{ n.title }}</span>
          <span class="dim">{{ n.detail }}</span>
        </div>
      </div>

      <div class="card scroll" style="padding: 0">
        <div style="padding: 14px 18px 4px"><span class="lbl">Ways in</span></div>
        <table class="t">
          <thead><tr><th scope="col">Listener</th><th scope="col">Address</th><th scope="col">Clients need</th></tr></thead>
          <tbody>
            <tr v-for="l in data.listeners" :key="l.name + l.address">
              <td style="font-weight: 700">{{ l.name }}</td>
              <td class="m">{{ l.protocol }} {{ l.address }}</td>
              <td>{{ l.protected_by }}</td>
            </tr>
          </tbody>
        </table>
        <div v-if="!data.listeners.length" class="empty">This program did not list its listeners.</div>
      </div>

      <div v-if="features.length" class="card stack">
        <span class="lbl">Features</span>
        <div class="grid" style="gap: 10px">
          <div v-for="f in features" :key="f.name" class="stack" style="gap: 4px; border: 1.5px solid var(--hair); padding: 12px" :style="{ background: f.enabled ? 'var(--tealbg)' : 'var(--card)' }">
            <div class="row" style="justify-content: space-between">
              <span style="font-weight: 700">{{ f.name }}</span>
              <span class="pill" :class="f.enabled ? 'ok' : f.compiled ? 'teal' : 'warn'">{{ f.enabled ? 'On' : f.compiled ? 'Off' : 'Not built in' }}</span>
            </div>
            <span class="dim" style="font-size: 13px">{{ f.description }}</span>
            <span v-if="f.flag && !f.enabled && f.compiled" class="m" style="font-size: 12px">Turn on with <code>{{ f.flag }}</code><template v-if="mayChange"> below</template></span>
          </div>
        </div>
      </div>
    </template>

    <LiveSettings />

    <div v-if="view" class="card stack" style="gap: 12px">
      <div class="row" style="justify-content: space-between; gap: 10px">
        <span class="lbl">Every setting</span>
        <div class="row" style="gap: 12px">
          <input v-model="query" class="in" style="width: 220px" placeholder="Find a setting" aria-label="Find a setting" />
          <label class="row m" style="gap: 6px; font-size: 12px"><input v-model="onlyChanged" type="checkbox" /> Only what is not the default</label>
        </div>
      </div>
      <p v-if="allows('configure') && view.trial" class="dim" style="margin: 0; font-size: 13px">Keep or undo the change being tried before making another.</p>
      <p v-else-if="!allows('configure')" class="dim" style="margin: 0; font-size: 13px">Only an admin changes settings.</p>
      <details v-for="[section, items] in sections" :key="section" :open="section !== 'Other' || !!query || items.some((s) => s.flag === focus || changes[s.flag])">
        <summary class="lbl" style="padding: 8px 0; border-bottom: 1.5px solid var(--line); cursor: pointer">{{ section }} <span class="dim">({{ items.length }})</span></summary>
        <SettingRow v-for="s in items" :key="s.flag" :s="s" :change="changes[s.flag]" :editable="mayChange" :focus="s.flag === focus" @change="(c) => edit(s.flag, c)" />
      </details>
      <div v-if="!sections.length" class="empty">{{ query ? 'No setting matches.' : 'Everything is at its default.' }}</div>
    </div>

    <ChangesTray
      v-if="view && Object.keys(changes).length"
      :changes="changes"
      :settings="view.settings"
      :keep-within="config?.keep_within ?? 120"
      :can-restart="view.can_restart"
      :safe-mode="view.safe_mode"
      @discard="changes = {}"
      @applied="applied"
    />

    <RestartWait v-if="restarting" :before="restarting.before" :why="restarting.why" :moved="restarting.moved" :keep-within="config?.keep_within ?? 120" @back="back" />
  </div>
</template>
