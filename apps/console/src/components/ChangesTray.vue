<script setup lang="ts">
// The changes noted on the settings page: checked by the relay's own
// parser and startup checks, then applied, which restarts the relay.
import { computed, ref, watch } from 'vue'
import { api } from '../lib/api'
import { shown, type Change, type Checked, type ConfigSetting, type Outcome } from '../lib/config'

const props = defineProps<{ changes: Record<string, Change>; settings: ConfigSetting[]; keepWithin: number; canRestart: boolean; safeMode: boolean }>()
const emit = defineEmits<{ discard: []; applied: [outcome: Outcome & { keep_within: number | null }] }>()

const checked = ref<Checked | null>(null)
const busy = ref(false)
const error = ref('')
const keep = ref(false)
const tab = ref<'command_line' | 'compose' | 'systemd'>('command_line')

// A new edit needs a new check.
watch(() => JSON.stringify(props.changes), () => {
  checked.value = null
  error.value = ''
})

const rows = computed(() =>
  Object.entries(props.changes).map(([flag, change]) => {
    const s = props.settings.find((x) => x.flag === flag)
    const label = s?.label || flag
    if (change === 'reset') return { flag, label, text: 'back to the command line' }
    if (s?.secret) return { flag, label, text: change.set === null ? 'turned off' : 'replaced' }
    return { flag, label, text: s ? `${shown(s)} to ${shown(s, change.set)}` : String(change.set) }
  }),
)
const risky = computed(() => (checked.value?.risky ?? []).length > 0)
const clean = computed(() => checked.value !== null && checked.value.errors.length === 0)

async function check() {
  busy.value = true
  error.value = ''
  try {
    checked.value = await api.post<Checked>('/config/check', { changes: props.changes })
    keep.value = keep.value || risky.value
  } catch (e) {
    error.value = (e as Error).message
  } finally {
    busy.value = false
  }
}

async function apply() {
  busy.value = true
  error.value = ''
  try {
    const outcome = await api.post<Outcome & { keep_within: number | null }>('/config/apply', { changes: props.changes, keep: keep.value })
    emit('applied', outcome)
  } catch (e) {
    error.value = (e as Error).message
  } finally {
    busy.value = false
  }
}

const applyLabel = computed(() => (props.safeMode ? 'Save for the next start' : props.canRestart ? 'Apply and restart' : 'Save'))
</script>

<template>
  <section class="card stack tray" aria-label="Changes not applied yet">
    <div class="row" style="justify-content: space-between; gap: 10px">
      <span class="lbl">{{ rows.length }} change{{ rows.length > 1 ? 's' : '' }} not applied</span>
      <button class="btn sm" type="button" :disabled="busy" @click="emit('discard')">Discard</button>
    </div>
    <ul class="stack" style="gap: 2px; margin: 0; padding-left: 18px; font-size: 13px">
      <li v-for="r in rows" :key="r.flag"><strong>{{ r.label }}</strong> <span class="m dim" style="font-size: 11px">{{ r.flag }}</span>: {{ r.text }}</li>
    </ul>

    <p v-if="error" class="banner bad" role="alert" style="margin: 0">{{ error }}</p>
    <template v-if="checked">
      <div v-for="e in checked.errors" :key="e" class="banner bad" role="alert"><span>{{ e }}</span></div>
      <div v-for="w in checked.warnings" :key="w" class="banner warn"><span>{{ w }}</span></div>
      <div v-if="clean" class="banner ok" role="status"><span>The relay would start on this. {{ safeMode ? 'It is saved for the next start without safe mode.' : canRestart ? 'Applying restarts it: clients reconnect on their own, and if it does not start it goes back by itself.' : 'Restart the relay to start on it.' }}</span></div>
      <label v-if="clean && canRestart && !safeMode" class="row" style="gap: 8px; font-size: 13px">
        <input v-model="keep" type="checkbox" :disabled="risky" />
        <span>Go back unless I keep it within {{ Math.round(keepWithin / 60) }} minutes<template v-if="risky"> (always, for {{ checked.risky.join(', ') }}: a mistake there could lock you out of the console)</template></span>
      </label>
      <div v-if="checked.command_line" class="stack" style="gap: 6px">
        <div class="row" style="justify-content: space-between; gap: 8px">
          <span class="lbl">To start it this way elsewhere</span>
          <div class="seg" role="group" aria-label="Format">
            <button v-for="t in (['command_line', 'compose', 'systemd'] as const)" :key="t" type="button" class="btn sm" :aria-pressed="tab === t" @click="tab = t">{{ { command_line: 'Command line', compose: 'Compose', systemd: 'systemd' }[t] }}</button>
          </div>
        </div>
        <pre class="code" style="margin: 0; padding: 12px; white-space: pre-wrap; font-size: 12px">{{ checked[tab] || 'Not available until the change checks out.' }}</pre>
      </div>
    </template>

    <div class="row" style="gap: 8px">
      <button v-if="!clean" class="btn p" type="button" :disabled="busy" @click="check">{{ busy ? 'Checking' : 'Check the change' }}</button>
      <button v-else class="btn p" type="button" :disabled="busy" @click="apply">{{ busy ? 'Applying' : applyLabel }}</button>
    </div>
  </section>
</template>

<style scoped>
.tray { position: sticky; bottom: 12px; z-index: 5; box-shadow: 4px 4px 0 var(--sh); border-color: var(--teal); }
</style>
