<script setup lang="ts">
// Bridges the relay runs itself: it listens and sends on this machine's
// network and ports, and each bridge writes to the router like a client,
// held to its namespace. Changes are live at once and kept in the file.
import { computed, onUnmounted, ref } from 'vue'
import BridgeForm from '../components/BridgeForm.vue'
import Confirm from '../components/Confirm.vue'
import Icon from '../components/Icon.vue'
import { api } from '../lib/api'
import { flow, reachLines, stateOf, type BridgeView, type BridgesBody, type HostedBridge } from '../lib/bridges'
import { ago } from '../lib/format'
import { usePoll } from '../lib/poll'
import { allows } from '../lib/session'

const { data, error, reload } = usePoll(() => api.get<BridgesBody>('/bridges'), 2000)

const editing = ref<{ bridge: HostedBridge; isNew: boolean } | null>(null)
const note = ref('')
const failed = ref('')
const saveError = ref('')
const filter = ref('')
const now = ref(Date.now())
const tick = setInterval(() => (now.value = Date.now()), 1000)
onUnmounted(() => clearInterval(tick))

const mayEdit = computed(() => allows('configure'))
const mayRestart = computed(() => allows('restart_bridges'))
const taken = computed(() => (data.value?.bridges ?? []).map((b) => b.settings.id))
const title = (name: string) => data.value?.protocols.find((p) => p.name === name)?.title ?? name
const rows = computed(() => {
  const q = filter.value.trim().toLowerCase()
  const all = data.value?.bridges ?? []
  return q ? all.filter((b) => [b.settings.id, b.settings.label ?? '', b.settings.protocol, b.status?.namespace ?? ''].some((t) => t.toLowerCase().includes(q))) : all
})

function open(b: BridgeView | null) {
  saveError.value = ''
  note.value = ''
  failed.value = ''
  editing.value = b ? { bridge: JSON.parse(JSON.stringify(b.settings)), isNew: false } : { bridge: { id: '', protocol: '' }, isNew: true }
}

async function save(bridge: HostedBridge) {
  saveError.value = ''
  failed.value = ''
  try {
    await api.post(`/bridges/${encodeURIComponent(bridge.id)}`, { bridge })
    note.value = `Saved ${bridge.id}.${bridge.enabled === false ? '' : ' It starts now.'}`
    editing.value = null
    await reload()
  } catch (e) {
    saveError.value = (e as Error).message
  }
}

async function act(b: BridgeView, what: 'restart' | 'remove' | 'toggle') {
  note.value = ''
  failed.value = ''
  const id = b.settings.id
  try {
    if (what === 'restart') {
      await api.post(`/bridges/${encodeURIComponent(id)}/restart`)
      note.value = `Restarted ${id}.`
    } else if (what === 'remove') {
      await api.post(`/bridges/${encodeURIComponent(id)}/remove`)
      if (editing.value?.bridge.id === id) editing.value = null
      note.value = `Removed ${id}. Its ports and devices are free again.`
    } else {
      const on = b.settings.enabled === false
      await api.post(`/bridges/${encodeURIComponent(id)}`, { bridge: { ...b.settings, enabled: on } })
      note.value = on ? `Turned ${id} on.` : `Turned ${id} off. Its ports and devices are free again.`
    }
  } catch (e) {
    failed.value = (e as Error).message
  }
  await reload()
}

const tapLink = (ns: string) => `/tap?patterns=${encodeURIComponent(`${ns}/**`)}`
const addressLink = (ns: string) => `/addresses?prefix=${encodeURIComponent(ns)}`
</script>

<template>
  <div class="page">
    <div class="page-head">
      <div class="intro">
        <h1 class="h" style="font-size: 34px">Bridges</h1>
        <span>Protocols the relay speaks itself, on this machine's network and ports: OSC from a desk, Art-Net and DMX out to lights, MQTT from sensors.</span>
      </div>
    </div>

    <p v-if="error" class="error">{{ error }}</p>

    <div v-if="data && !data.hosting" class="banner warn">
      <Icon name="alert" />
      <div class="stack" style="gap: 4px">
        <b>This relay runs no bridges.</b>
        <span>It was built without them. A relay built with the <code>bridges</code> feature (the <code>full</code> build has it) runs them from this page.</span>
      </div>
    </div>

    <template v-else-if="data">
      <p class="dim m" style="margin: 0; font-size: 12px">Kept in {{ data.file }}. Changes are live at once.</p>

      <div class="row" style="gap: 8px">
        <button v-if="mayEdit" class="btn p" :disabled="!data.protocols.length" @click="open(null)">Add a bridge</button>
        <input v-model="filter" class="in" style="flex: 1 1 200px; max-width: 320px" placeholder="Find a bridge" aria-label="Find a bridge" />
      </div>
      <p v-if="failed" class="banner bad" role="alert">{{ failed }}</p>
      <p v-if="note" class="banner ok" role="status">{{ note }}</p>
      <p v-if="saveError" class="error">{{ saveError }}</p>

      <BridgeForm v-if="editing" :key="editing.bridge.id || 'new'" :bridge="editing.bridge" :is-new="editing.isNew" :protocols="data.protocols" :taken="taken" :addresses="data.addresses" @save="save" @cancel="editing = null" />

      <div v-if="!data.bridges.length && !editing" class="card stack" style="gap: 8px">
        <b>No bridges yet.</b>
        <span class="dim">A bridge turns a protocol into addresses on this relay. An OSC bridge on port 9000 puts a desk's <code>/fader/1</code> at <code>/osc/fader/1</code>, where any app can read it, and sends what apps write there back to the desk.</span>
        <span v-if="!mayEdit" class="dim">An admin adds them.</span>
      </div>

      <ul class="list" style="list-style: none; margin: 0; padding: 0">
        <li v-for="b in rows" :key="b.settings.id" class="card stack" style="gap: 8px; margin-bottom: 10px" :style="b.settings.enabled === false ? 'opacity: 0.7' : ''">
          <div class="row" style="gap: 10px; justify-content: space-between; flex-wrap: wrap">
            <div class="row" style="gap: 8px; flex-wrap: wrap">
              <span class="pill" :class="stateOf(b, now).cls">{{ stateOf(b, now).text }}</span>
              <b class="m">{{ b.settings.id }}</b>
              <span class="dim">{{ title(b.settings.protocol) }}</span>
              <span v-if="b.settings.label" class="dim">{{ b.settings.label }}</span>
            </div>
            <div class="row" style="gap: 6px">
              <button v-if="mayRestart && b.settings.enabled !== false" class="btn sm" @click="act(b, 'restart')">Restart</button>
              <template v-if="mayEdit">
                <button class="btn sm" @click="act(b, 'toggle')">{{ b.settings.enabled === false ? 'Turn on' : 'Turn off' }}</button>
                <button class="btn sm" @click="open(b)">Change</button>
                <Confirm small danger label="Remove" :confirm="`Remove ${b.settings.id}?`" @yes="act(b, 'remove')" />
              </template>
            </div>
          </div>

          <p v-if="b.status?.error && (b.status.state === 'retrying' || b.status.state === 'failed')" class="banner" :class="b.status.state === 'failed' ? 'bad' : 'warn'" style="margin: 0">
            {{ b.status.error }}<template v-if="b.status.state === 'failed'">. Change its settings to start it.</template><template v-else-if="b.status.restarts"> ({{ b.status.restarts === 1 ? '1 try' : `${b.status.restarts} tries` }} so far)</template>
          </p>

          <div class="stack" style="gap: 2px">
            <span v-for="l in reachLines(b.status?.reach ?? { every_interface: false, clients_write: false })" :key="l" class="m" style="font-size: 12px">{{ l }}</span>
            <span v-if="b.status?.reach.clients_write" class="warnline" style="font-size: 12px">Its clients write to the router as this bridge{{ b.status.reach.every_interface ? ', from anywhere on the network' : '' }}.</span>
          </div>

          <div v-if="b.status && b.settings.enabled !== false" class="row" style="gap: 16px; flex-wrap: wrap; font-size: 12px">
            <span>In: {{ flow(b.status.counts.to_router, b.status.counts.last_to_router) }}</span>
            <span>Out: {{ flow(b.status.counts.from_router, b.status.counts.last_from_router) }}</span>
            <span v-if="b.status.counts.dropped" class="warnline">Dropped {{ b.status.counts.dropped.toLocaleString() }}</span>
            <span v-if="b.status.counts.output_errors + b.status.counts.router_errors" class="warnline">Errors {{ (b.status.counts.output_errors + b.status.counts.router_errors).toLocaleString() }}</span>
            <span v-if="b.status.link?.state === 'up'" class="dim">Connected {{ ago(b.status.link.since) }}</span>
            <span v-else-if="b.status.link?.state === 'down'" class="warnline">Lost {{ ago(b.status.link.since) }}{{ b.status.link.reason ? `: ${b.status.link.reason}` : '' }}</span>
          </div>
          <span v-if="b.status?.last_error && b.status.state === 'running'" class="dim" style="font-size: 12px">Last problem {{ ago(b.status.last_error.at) }}: {{ b.status.last_error.text }}</span>

          <div v-if="b.status?.namespace" class="row" style="gap: 12px; font-size: 12px">
            <span class="m">{{ b.status.namespace }}</span>
            <RouterLink :to="tapLink(b.status.namespace)">Watch it</RouterLink>
            <RouterLink :to="addressLink(b.status.namespace)">Its values</RouterLink>
          </div>
        </li>
      </ul>
      <p v-if="data.bridges.length && !rows.length" class="dim">No bridge matches "{{ filter }}".</p>
    </template>
  </div>
</template>

<style scoped>
.warnline { color: var(--warn, inherit); }
</style>
