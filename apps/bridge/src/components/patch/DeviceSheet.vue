<script setup lang="ts">
// Set up a new device from a category, or change or remove one.
import { computed, markRaw, ref, type Component } from 'vue'
import type { Connection, Protocol } from '../../lib/types'
import type { Category } from '../../lib/catalog'
import { categoryOf } from '../../lib/catalog'
import { KIND_NAMES, isIndustrial, namespaceFor, receives, sends, type Side } from '../../lib/patch-model'
import { ALL_KINDS, browses, deviceNoun, hasPoints, planPointJacks, type Kind } from '../../lib/industrial'
import { namespaceOf } from '../../lib/signal-address'
import { useConnections } from '../../composables/useConnections'
import { usePatch } from '../../composables/usePatch'
import { useStudio } from '../../composables/useStudio'
import { useNotifications } from '../../composables/useNotifications'
import { useUi } from '../../composables/useUi'
import { useGateways } from '../../composables/useGateways'
import OscForm from '../forms/OscForm.vue'
import MidiForm from '../forms/MidiForm.vue'
import MqttForm from '../forms/MqttForm.vue'
import WebSocketForm from '../forms/WebSocketForm.vue'
import SocketIoForm from '../forms/SocketIoForm.vue'
import HttpForm from '../forms/HttpForm.vue'
import ArtNetForm from '../forms/ArtNetForm.vue'
import SacnForm from '../forms/SacnForm.vue'
import DmxForm from '../forms/DmxForm.vue'
import IndustrialForm from '../forms/IndustrialForm.vue'
import Sheet from './Sheet.vue'
import ReachBox from './ReachBox.vue'
import KindChooser from './KindChooser.vue'

const FORMS: Record<Protocol, Component> = {
  osc: markRaw(OscForm),
  midi: markRaw(MidiForm),
  mqtt: markRaw(MqttForm),
  websocket: markRaw(WebSocketForm),
  socketio: markRaw(SocketIoForm),
  http: markRaw(HttpForm),
  artnet: markRaw(ArtNetForm),
  sacn: markRaw(SacnForm),
  dmx: markRaw(DmxForm),
  modbus: markRaw(IndustrialForm),
  'modbus-rtu': markRaw(IndustrialForm),
  opcua: markRaw(IndustrialForm),
  s7: markRaw(IndustrialForm),
  melsec: markRaw(IndustrialForm),
  fins: markRaw(IndustrialForm),
  knx: markRaw(IndustrialForm),
  iec104: markRaw(IndustrialForm),
  iec61850: markRaw(IndustrialForm),
  'iec61850-goose': markRaw(IndustrialForm),
  can: markRaw(IndustrialForm),
  j1939: markRaw(IndustrialForm),
  canopen: markRaw(IndustrialForm),
  mbus: markRaw(IndustrialForm),
  logix: markRaw(IndustrialForm),
  ads: markRaw(IndustrialForm),
  bacnet: markRaw(IndustrialForm),
  sparkplug: markRaw(IndustrialForm),
  zigbee2mqtt: markRaw(IndustrialForm),
  'zwave-js-ui': markRaw(IndustrialForm),
  chirpstack: markRaw(IndustrialForm),
  ttn: markRaw(IndustrialForm),
  mtconnect: markRaw(IndustrialForm),
  'opcua-pubsub': markRaw(IndustrialForm),
}

const props = defineProps<{ side: Side; category?: Category; connection?: Connection }>()
const emit = defineEmits<{ done: [id: string | null]; close: [] }>()

const { connections, add, edit, remove, restart } = useConnections()
const { forgetDevice, cables, placeNew, placeOn, isOn, state, addJack, updateJack, removeJack, together } = usePatch()
const { studio } = useStudio()
const { notify } = useNotifications()
const { mode } = useUi()
const gateways = useGateways()

const editing = computed(() => !!props.connection)
const name = ref(props.connection?.name ?? '')
const config = ref<Record<string, any>>(props.connection ? { ...props.connection } : { ...(props.category?.preset ?? {}) })
// The form can change it: a Modbus device on the network or a serial line.
const protocol = computed<Protocol>(() => (config.value.protocol || config.value.type || props.category?.protocol) as Protocol)
const industrial = computed(() => isIndustrial(protocol.value))
// A category of several protocols asks what the device is first.
const choosing = computed(() => !protocol.value && !!props.category?.kinds)
const chosen = computed(() => ALL_KINDS.find((k) => k.protocol === (protocol.value === 'modbus-rtu' ? 'modbus' : protocol.value)))
const kind = computed(() =>
  (industrial.value ? chosen.value?.title : undefined)
  ?? props.category?.title ?? (props.connection ? categoryOf(props.connection, props.side)?.title : '') ?? KIND_NAMES[protocol.value]
)

function choose(k: Kind) {
  config.value = { ...k.preset, protocol: k.protocol, type: k.protocol }
}

/** Modbus on the network and on a serial line share /modbus. */
const family = (p: string) => (p === 'modbus-rtu' ? 'modbus' : p)
const busy = ref(false)
const confirmRemove = ref(false)

// A device that also works the other way can show on that rail too.
const other = computed<Side>(() => (props.side === 'in' ? 'out' : 'in'))
const canOther = computed(() => {
  const c = { ...config.value, protocol: protocol.value } as Connection
  return other.value === 'in' ? sends(c) : receives(c)
})
const onOther = ref(props.connection ? isOn(props.connection.id, other.value) : false)

const cableCount = computed(() =>
  props.connection ? cables.value.filter((c) => c.jacks.in[0] === props.connection!.id || c.jacks.out[0] === props.connection!.id).length : 0
)

const placeholder = computed(() => {
  if (props.category?.id === 'controller') return 'Launchpad, keyboard...'
  if (props.category?.id === 'app') return 'iPad TouchOSC'
  if (props.category?.id === 'visuals') return 'Resolume'
  if (props.category?.id?.startsWith('lights')) return 'Stage lights'
  if (props.category?.id === 'sensor') return 'Greenhouse sensors'
  if (industrial.value) {
    const p = protocol.value
    if (p === 'opcua') return 'Plant SCADA'
    if (p === 'sparkplug') return 'Plant broker'
    if (p === 'zigbee2mqtt') return 'Zigbee house'
    if (p === 'zwave-js-ui') return 'Z-Wave house'
    if (p === 'chirpstack' || p === 'ttn') return 'Field sensors'
    if (p === 'mtconnect') return 'Machine shop'
    if (p === 'opcua-pubsub') return 'Line 2 data sets'
    if (p === 'knx') return 'House lighting'
    if (p === 'iec104') return 'Substation 4'
    if (p === 'iec61850') return 'Feeder bay 3'
    if (p === 'iec61850-goose') return 'Station bus'
    if (p === 'can') return 'Test bench'
    if (p === 'j1939') return 'Truck'
    if (p === 'canopen') return 'Packaging line I/O'
    if (p === 'mbus') return 'Plant room meters'
    if (p === 'bacnet') return 'Rooftop unit 2'
    if (p.startsWith('modbus')) return 'Power meter'
    return 'Line 1 PLC'
  }
  return props.category?.title ?? 'Name'
})

/** Listen on every network, for the reach box's "Let other computers in". */
function openUp() {
  const key = protocol.value === 'osc' ? 'bind' : 'host'
  const next: Record<string, any> = { ...config.value, [key]: '0.0.0.0' }
  // The HTTP server refuses the network without a token.
  if (protocol.value === 'http' && !next.authToken) next.authToken = randomToken()
  config.value = next
}

function randomToken() {
  const abc = 'ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnpqrstuvwxyz23456789'
  return Array.from(crypto.getRandomValues(new Uint8Array(24)), (b) => abc[b % abc.length]).join('')
}

async function save() {
  if (!studio.value) {
    notify('Start the Studio first: it carries every signal.', 'error')
    return
  }
  // A gateway reads only its points: with none it would not start.
  if (industrial.value && hasPoints(protocol.value) && !(config.value.points ?? []).some((p: { name?: string; source?: string }) => p.name && p.source)) {
    notify(`Give it at least one point to read: ${browses(protocol.value) ? `browse the ${deviceNoun(protocol.value)}, paste a tag list or add one` : 'paste a tag list or add one'}.`, 'error')
    return
  }
  busy.value = true
  const finalName = name.value.trim() || placeholder.value.replace(/\.\.\.$/, '')
  const taken = (connections.value as Connection[])
    .filter((c) => c.id !== props.connection?.id && family(c.protocol || c.type) === family(protocol.value))
    .map((c) => namespaceOf(protocol.value, c.namespace))
  const next: Partial<Connection> = {
    ...config.value,
    name: finalName,
    protocol: protocol.value,
    type: protocol.value,
    routerId: props.connection?.routerId ?? studio.value.id,
  }
  // Each device its own namespace, so values reach it and no other.
  if (!editing.value && !next.namespace && protocol.value !== 'socketio') {
    next.namespace = namespaceFor(protocol.value, finalName, taken)
  }
  let ok: boolean
  if (editing.value) {
    edit(props.connection!.id)
    gateways.forget(props.connection!.id)
    ok = await add({ ...next, id: props.connection!.id })
    if (ok && industrial.value) followPoints(props.connection!.id, props.connection, next)
  } else {
    const id = Date.now().toString()
    placeNew(id, props.side)
    ok = await add({ ...next, id })
    if (ok && industrial.value) {
      followPoints(id, undefined, next)
      // Writes turned on while adding it: it takes cables, so it shows there.
      if (props.side === 'in' && next.writes) placeOn(id, 'out', true)
    }
    if (ok) notify(`Added ${finalName}`, 'success')
    busy.value = false
    emit('done', ok ? id : null)
    return
  }
  if (canOther.value && onOther.value !== isOn(props.connection!.id, other.value)) {
    placeOn(props.connection!.id, other.value, onOther.value)
  }
  busy.value = false
  if (ok) notify(`Saved ${finalName}`, 'success')
  emit('done', ok ? props.connection!.id : null)
}

/** An industrial device's jacks follow its points: see planPointJacks. */
function followPoints(id: string, before: Partial<Connection> | undefined, after: Partial<Connection>) {
  const plan = planPointJacks(state.value.jacks[id] ?? { inputs: [], outputs: [] }, before, after)
  if (!plan.add.length && !plan.update.length && !plan.remove.length) return
  together(() => {
    for (const r of plan.remove) removeJack(id, r.side, r.id)
    for (const u of plan.update) updateJack(id, u.side, u.id, u.change)
    for (const a of plan.add) addJack(id, a.side, a.jack)
  })
}

async function removeDevice() {
  if (!confirmRemove.value) {
    confirmRemove.value = true
    return
  }
  const c = props.connection!
  await remove(c.id)
  forgetDevice(c.id)
  gateways.forget(c.id)
  notify(`Removed ${c.name}${cableCount.value ? ` and its ${cableCount.value} cables` : ''}`, 'success')
  emit('done', null)
}

/** Start it again, forgetting what its gateway said before. */
async function restartDevice(id: string) {
  gateways.forget(id)
  await restart(id)
}
</script>

<template>
  <Sheet
    :title="editing ? connection!.name : `Set up: ${kind}`"
    :subtitle="editing ? (kind === (KIND_NAMES[protocol] ?? protocol) ? kind : `${kind}, ${KIND_NAMES[protocol] ?? protocol}`) : choosing ? 'What is it?' : 'Name it the way you would say it out loud.'"
    :wide="industrial"
    @close="emit('close')"
  >
    <KindChooser v-if="choosing" :kinds="category!.kinds!" @choose="choose" />
    <form v-else id="device-form" class="form" @submit.prevent="save">
      <label class="pb-label" for="device-name">Name</label>
      <input id="device-name" v-model="name" class="pb-input prose" :placeholder="placeholder" autocomplete="off" />
      <p v-if="connection?.error" class="problem">{{ connection.error }}</p>
      <ReachBox :protocol="protocol" :side="side" :config="config" @open-up="openUp" />
      <div class="protocol" :class="{ simple: mode === 'simple' }">
        <component :is="FORMS[protocol]" v-model="config" />
      </div>
      <div v-if="editing && canOther" class="opt">
        <div>
          <b>Show it under {{ other === 'out' ? 'Outputs' : 'Inputs' }} too</b>
          <small>{{ other === 'out' ? 'It can also receive: cables can run to it.' : 'It also sends: cables can run from it.' }}</small>
        </div>
        <button type="button" class="pb-switch" role="switch" :aria-checked="onOther" :aria-label="`Show it under ${other === 'out' ? 'Outputs' : 'Inputs'} too`" @click="onOther = !onOther" />
      </div>
    </form>
    <template #footer>
      <template v-if="editing">
        <button type="button" class="pb-btn danger" :disabled="busy" @click="removeDevice">
          {{ confirmRemove ? (cableCount ? `Remove it and ${cableCount} cables` : 'Remove it') : 'Remove' }}
        </button>
        <button type="button" class="pb-btn quiet" :disabled="busy" @click="restartDevice(connection!.id)">Restart</button>
        <span class="grow" />
      </template>
      <button v-if="!editing && category?.kinds && !choosing" type="button" class="pb-btn quiet" @click="config = { ...(category.preset ?? {}) }">Back</button>
      <span v-if="!editing && category?.kinds" class="grow" />
      <button type="button" class="pb-btn" @click="emit('close')">Cancel</button>
      <button v-if="!choosing" type="submit" form="device-form" class="pb-btn primary" :disabled="busy">
        {{ busy ? 'Starting' : editing ? 'Save' : 'Add it' }}
      </button>
    </template>
  </Sheet>
</template>

<style scoped>
.form { display: flex; flex-direction: column; }
.protocol { margin-top: var(--sp4); }
.problem { margin-top: var(--sp2); padding: var(--sp2) var(--sp3); border-radius: var(--r-ctl); background: var(--ember-wash); color: var(--ember); font: 600 13px/1.4 var(--font-body); }
.grow { flex: 1; }
.opt { display: flex; align-items: center; gap: var(--sp3); margin-top: var(--sp2); padding: var(--sp3) 0; border-top: 1.5px solid var(--seam); }
.opt > div { flex: 1; display: flex; flex-direction: column; gap: 2px; }
.opt b { font: 700 14px/1.3 var(--font-body); color: var(--ink); }
.opt small { font: 500 12px/1.4 var(--font-body); color: var(--pencil); }

/* The protocol forms, in PEGBOARD. They are shared with older pages, so
   they are restyled here rather than at their source. */
.protocol :deep(.form-group) { margin-bottom: var(--sp4); }
.protocol :deep(.form-label) { display: flex; align-items: center; gap: var(--sp2); margin-bottom: var(--sp1); font: 700 13px/1.3 var(--font-body); color: var(--ink); letter-spacing: 0; text-transform: none; }
.protocol :deep(.form-hint) { margin-top: var(--sp1); font: 500 12px/1.4 var(--font-body); color: var(--pencil); }
.protocol :deep(.input), .protocol :deep(select), .protocol :deep(textarea) {
  width: 100%; min-height: 34px; padding: 0 var(--sp3); border: 1.5px solid var(--rule); border-radius: var(--r-ctl);
  background: var(--leaf); color: var(--ink); font: 500 13px/1.4 var(--font-code); box-shadow: none;
}
.protocol :deep(textarea) { padding: var(--sp2) var(--sp3); resize: vertical; }
.protocol :deep(.input:focus), .protocol :deep(select:focus), .protocol :deep(textarea:focus) { outline: none; border-color: var(--verdigris); box-shadow: 0 0 0 3px var(--verdigris-wash); }
.protocol :deep(.collapsible-header) { border-top: 1.5px solid var(--seam); padding: var(--sp3) 0 var(--sp2); font: 700 13px/1 var(--font-body); letter-spacing: 0; color: var(--graphite); }
.protocol :deep(.collapsible-header:hover) { color: var(--ink); }
.protocol :deep(input[type='checkbox']) { accent-color: var(--verdigris); width: 16px; height: 16px; }
</style>
