<script setup lang="ts">
// Set up a new device from a category, or change or remove one.
import { computed, markRaw, ref, type Component } from 'vue'
import type { Connection, Protocol } from '../../lib/types'
import type { Category } from '../../lib/catalog'
import { categoryOf } from '../../lib/catalog'
import { KIND_NAMES, namespaceFor, receives, sends, type Side } from '../../lib/patch-model'
import { namespaceOf } from '../../lib/signal-address'
import { useConnections } from '../../composables/useConnections'
import { usePatch } from '../../composables/usePatch'
import { useStudio } from '../../composables/useStudio'
import { useNotifications } from '../../composables/useNotifications'
import { useUi } from '../../composables/useUi'
import OscForm from '../forms/OscForm.vue'
import MidiForm from '../forms/MidiForm.vue'
import MqttForm from '../forms/MqttForm.vue'
import WebSocketForm from '../forms/WebSocketForm.vue'
import SocketIoForm from '../forms/SocketIoForm.vue'
import HttpForm from '../forms/HttpForm.vue'
import ArtNetForm from '../forms/ArtNetForm.vue'
import SacnForm from '../forms/SacnForm.vue'
import DmxForm from '../forms/DmxForm.vue'
import Sheet from './Sheet.vue'
import ReachBox from './ReachBox.vue'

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
}

const props = defineProps<{ side: Side; category?: Category; connection?: Connection }>()
const emit = defineEmits<{ done: [id: string | null]; close: [] }>()

const { connections, add, edit, remove, restart } = useConnections()
const { forgetDevice, cables, placeNew, placeOn, isOn } = usePatch()
const { studio } = useStudio()
const { notify } = useNotifications()
const { mode } = useUi()

const editing = computed(() => !!props.connection)
const protocol = computed<Protocol>(() => (props.connection?.protocol || props.connection?.type || props.category?.protocol) as Protocol)
const kind = computed(() =>
  props.category?.title ?? (props.connection ? categoryOf(props.connection, props.side)?.title : '') ?? KIND_NAMES[protocol.value]
)

const name = ref(props.connection?.name ?? '')
const config = ref<Record<string, any>>(props.connection ? { ...props.connection } : { ...(props.category?.preset ?? {}) })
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
  busy.value = true
  const finalName = name.value.trim() || placeholder.value.replace(/\.\.\.$/, '')
  const taken = (connections.value as Connection[])
    .filter((c) => c.id !== props.connection?.id && (c.protocol || c.type) === protocol.value)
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
    ok = await add({ ...next, id: props.connection!.id })
  } else {
    const id = Date.now().toString()
    placeNew(id, props.side)
    ok = await add({ ...next, id })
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

async function removeDevice() {
  if (!confirmRemove.value) {
    confirmRemove.value = true
    return
  }
  const c = props.connection!
  await remove(c.id)
  forgetDevice(c.id)
  notify(`Removed ${c.name}${cableCount.value ? ` and its ${cableCount.value} cables` : ''}`, 'success')
  emit('done', null)
}
</script>

<template>
  <Sheet
    :title="editing ? connection!.name : `Set up: ${kind}`"
    :subtitle="editing ? `${kind}, ${KIND_NAMES[protocol] ?? protocol}` : 'Name it the way you would say it out loud.'"
    @close="emit('close')"
  >
    <form id="device-form" class="form" @submit.prevent="save">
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
        <button type="button" class="pb-btn quiet" :disabled="busy" @click="restart(connection!.id)">Restart</button>
        <span class="grow" />
      </template>
      <button type="button" class="pb-btn" @click="emit('close')">Cancel</button>
      <button type="submit" form="device-form" class="pb-btn primary" :disabled="busy">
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
