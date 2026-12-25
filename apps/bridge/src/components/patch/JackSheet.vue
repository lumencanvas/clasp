<script setup lang="ts">
// Add a target to an output, or change or remove any jack.
import { computed, ref } from 'vue'
import type { Connection } from '../../lib/types'
import { usePatch, type Device } from '../../composables/usePatch'
import { useUi } from '../../composables/useUi'
import { endpointLabel, endpointOn, universeOf, type Jack, type Side } from '../../lib/patch-model'
import { SIG_ORDER, SIG_TYPES, sigColor, type SigType } from '../../lib/signal-types'
import { useNotifications } from '../../composables/useNotifications'
import Sheet from './Sheet.vue'

const props = defineProps<{ device: Device; side: Side; jack?: Jack }>()
const emit = defineEmits<{ close: [] }>()

const { addJack, updateJack, removeJack, cables } = usePatch()
const { mode } = useUi()
const { notify } = useNotifications()

const conn = computed<Connection | null>(() => props.device.connection ?? null)
const protocol = computed(() => props.device.protocol)
const dmxLike = computed(() => ['artnet', 'sacn', 'dmx'].includes(protocol.value))
const isMidi = computed(() => protocol.value === 'midi')
const editing = computed(() => !!props.jack)
/** Where it points can change when adding, and in Pro. */
const showWhere = computed(() => props.side === 'out' && (!editing.value || mode.value === 'pro'))

const e = props.jack?.endpoint
const name = ref(props.jack?.name ?? '')
const type = ref<SigType>(props.jack?.type ?? 'value')
const min = ref(props.jack?.min ?? (dmxLike.value ? 0 : 0))
const max = ref(props.jack?.max ?? (dmxLike.value ? 255 : isMidi.value ? 127 : 1))
const unit = ref(props.jack?.unit ?? '')
const channel = ref<number>(e?.dmxChannel ?? 1)
const universe = ref<number | ''>(e?.dmxUniverse ?? '')
const count = ref(1)
const midiKind = ref<'cc' | 'noteon'>((e?.midiType as any) === 'noteon' ? 'noteon' : 'cc')
const midiChannel = ref<number>(e?.midiChannel ?? 1)
const midiNumber = ref<number>(e?.midiNumber ?? 1)
const path = ref(
  e?.address && conn.value?.namespace && e.address.startsWith(conn.value.namespace)
    ? e.address.slice(conn.value.namespace.length) || '/'
    : e?.address ?? ''
)
const confirm = ref(false)

const cableCount = computed(() =>
  props.jack ? cables.value.filter((c) => {
    const [d, j] = props.side === 'in' ? c.jacks.in : c.jacks.out
    return d === props.device.id && j === props.jack!.id
  }).length : 0
)

const defaultUniverse = computed(() => (conn.value ? universeOf(conn.value) : 0))

function endpointFor(offset: number) {
  if (dmxLike.value) {
    return endpointOn(conn.value, 'out', {
      dmxChannel: channel.value + offset,
      dmxUniverse: universe.value === '' ? undefined : Number(universe.value),
    })
  }
  if (isMidi.value) {
    return endpointOn(conn.value, 'out', {
      midiType: midiKind.value,
      midiChannel: midiChannel.value,
      midiNumber: midiNumber.value + offset,
    })
  }
  const p = path.value.trim() || '/value'
  return endpointOn(conn.value, 'out', { address: p.startsWith('/') ? p : `/${p}` })
}

const preview = computed(() => endpointLabel(endpointFor(0)))
const canCount = computed(() => !editing.value && (dmxLike.value || isMidi.value))

function save() {
  const base = name.value.trim()
  if (editing.value) {
    const change: Partial<Jack> = { name: base || props.jack!.name, type: type.value, min: min.value, max: max.value, unit: unit.value }
    if (showWhere.value) change.endpoint = endpointFor(0)
    updateJack(props.device.id, props.side, props.jack!.id, change)
    notify(`Saved ${change.name}`, 'success')
    emit('close')
    return
  }
  const n = canCount.value ? Math.max(1, Math.min(512, count.value)) : 1
  for (let i = 0; i < n; i++) {
    const fallback = dmxLike.value ? `Channel ${channel.value + i}` : isMidi.value ? `${midiKind.value === 'cc' ? 'CC' : 'Note'} ${midiNumber.value + i}` : path.value.split('/').filter(Boolean).pop() || 'Value'
    addJack(props.device.id, 'out', {
      name: base ? (n > 1 ? `${base} ${i + 1}` : base) : fallback,
      endpoint: endpointFor(i),
      type: type.value,
      min: min.value,
      max: max.value,
      unit: unit.value,
    })
  }
  notify(n > 1 ? `Added ${n} targets to ${props.device.name}` : `Added a target to ${props.device.name}`, 'success')
  emit('close')
}

function remove() {
  if (!confirm.value) {
    confirm.value = true
    return
  }
  removeJack(props.device.id, props.side, props.jack!.id)
  notify(`Removed ${props.jack!.name}`, 'success')
  emit('close')
}
</script>

<template>
  <Sheet
    :title="editing ? jack!.name : `Add a target to ${device.name}`"
    :subtitle="editing ? `${side === 'in' ? 'Comes from' : 'Goes to'} ${endpointLabel(jack!.endpoint)}` : 'Something on it a cable can control.'"
    @close="emit('close')"
  >
    <form id="jack-form" class="form" @submit.prevent="save">
      <label class="pb-label" for="jack-name">Name</label>
      <input id="jack-name" v-model="name" class="pb-input prose" :placeholder="dmxLike ? 'Brightness' : isMidi ? 'Cutoff' : 'Opacity'" autocomplete="off" />

      <template v-if="showWhere">
        <div v-if="dmxLike" class="row">
          <label>Channel <input v-model.number="channel" class="pb-input" type="number" min="1" max="512" /></label>
          <label>Universe <input v-model="universe" class="pb-input" type="number" min="0" :placeholder="`${defaultUniverse}, the device's`" /></label>
          <label v-if="canCount">How many <input v-model.number="count" class="pb-input" type="number" min="1" max="512" /></label>
        </div>
        <div v-else-if="isMidi" class="row">
          <label>Kind
            <select v-model="midiKind" class="pb-select"><option value="cc">Control change</option><option value="noteon">Note</option></select>
          </label>
          <label>Channel <input v-model.number="midiChannel" class="pb-input" type="number" min="1" max="16" /></label>
          <label>{{ midiKind === 'cc' ? 'Controller' : 'Note' }} <input v-model.number="midiNumber" class="pb-input" type="number" min="0" max="127" /></label>
          <label v-if="canCount">How many <input v-model.number="count" class="pb-input" type="number" min="1" max="128" /></label>
        </div>
        <div v-else class="row one">
          <label>Address <input v-model="path" class="pb-input" placeholder="/composition/layers/1/video/opacity" spellcheck="false" /></label>
        </div>
        <p class="pb-hint where">Sends to <code>{{ preview }}</code></p>
      </template>

      <fieldset v-if="side === 'in'" class="types">
        <legend class="pb-label">What kind of signal</legend>
        <label v-for="t in SIG_ORDER" :key="t" :class="{ on: type === t }">
          <input v-model="type" type="radio" :value="t" />
          <span class="sw" :style="{ background: sigColor(t) }" />
          <b>{{ SIG_TYPES[t].label }}</b>
          <small>{{ SIG_TYPES[t].short }}</small>
        </label>
      </fieldset>

      <div class="row range">
        <label>Lowest <input v-model.number="min" class="pb-input" type="number" /></label>
        <label>Highest <input v-model.number="max" class="pb-input" type="number" /></label>
        <label>Unit <input v-model="unit" class="pb-input" placeholder="%, Hz, C" maxlength="6" /></label>
      </div>
      <p class="pb-hint">New cables start from this range.</p>
    </form>
    <template #footer>
      <template v-if="editing">
        <button type="button" class="pb-btn danger" @click="remove">
          {{ confirm ? (cableCount ? `Remove it and ${cableCount} cables` : 'Remove it') : 'Remove' }}
        </button>
        <span class="grow" />
      </template>
      <button type="button" class="pb-btn" @click="emit('close')">Cancel</button>
      <button type="submit" form="jack-form" class="pb-btn primary">{{ editing ? 'Save' : count > 1 && canCount ? `Add ${count}` : 'Add it' }}</button>
    </template>
  </Sheet>
</template>

<style scoped>
.form { display: flex; flex-direction: column; gap: var(--sp2); }
.row { display: grid; grid-template-columns: repeat(auto-fit, minmax(110px, 1fr)); gap: var(--sp3); margin-top: var(--sp3); }
.row.one { grid-template-columns: 1fr; }
.row label { display: flex; flex-direction: column; gap: 4px; font: 700 13px/1 var(--font-body); }
.where code { font-family: var(--font-code); color: var(--graphite); }
.types { border: 0; margin-top: var(--sp3); display: flex; flex-wrap: wrap; gap: var(--sp2); }
.types legend { width: 100%; }
.types label {
  display: flex; align-items: center; gap: 6px;
  padding: 6px 10px; border: 1.5px solid var(--rule); border-radius: var(--r-ctl);
  background: var(--leaf); cursor: pointer; font: 700 13px/1 var(--font-body);
}
.types label.on { border-color: var(--verdigris); background: var(--verdigris-wash); }
.types input { position: absolute; opacity: 0; pointer-events: none; }
.types label:focus-within { outline: 2px solid var(--verdigris); outline-offset: 2px; }
.types small { color: var(--pencil); font-weight: 500; }
.sw { width: 10px; height: 10px; border-radius: 3px; }
.grow { flex: 1; }
</style>
