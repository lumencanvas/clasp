<script setup lang="ts">
// Set up a new device from a category, or change or remove one.
import { computed, markRaw, ref, type Component } from 'vue'
import type { Connection, Protocol } from '../../lib/types'
import type { Category } from '../../lib/catalog'
import { categoryOf } from '../../lib/catalog'
import { KIND_NAMES, namespaceFor, type Side } from '../../lib/patch-model'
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
const { forgetDevice, cables } = usePatch()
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
    ok = await add({ ...next, id })
    if (ok) notify(`Added ${finalName}`, 'success')
    busy.value = false
    emit('done', ok ? id : null)
    return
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
      <div class="protocol" :class="{ simple: mode === 'simple' }">
        <component :is="FORMS[protocol]" v-model="config" />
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
</style>
