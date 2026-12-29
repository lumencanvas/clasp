<script setup lang="ts">
// OPC UA PubSub's own settings, for the industrial form: where it is heard
// (UDP, a multicast group or this computer's address, or an MQTT broker)
// and, under More settings, which publishers are taken, whether a new
// writer is asked for its metadata, when a silent data set is in doubt,
// and metadata given for publishers that send none. Nothing is listed:
// every field heard comes in, under the address prefix.
import { computed, ref } from 'vue'
import type { Connection } from '../../lib/types'

const props = defineProps<{ connection: Connection; device: Record<string, unknown>; more?: boolean }>()
// A change of several fields goes as one patch: one emit each would build
// on the same connection, and the last would undo the others.
const emit = defineEmits<{
  patch: [change: Partial<Connection>]
  set: [key: string, value: string | number | boolean | undefined, numeric?: boolean]
}>()

const via = computed(() => props.connection.pubsubVia ?? 'udp')
const shown = (key: string) => (props.device[key] === undefined ? '' : String(props.device[key]))

/** A list option as typed: names with commas between. */
function listOf(key: string): string {
  const v = props.device[key]
  return Array.isArray(v) ? v.join(', ') : typeof v === 'string' ? v : ''
}
function setList(key: string, text: string) {
  const names = text.split(',').map((n) => n.trim()).filter(Boolean)
  if (!names.length) emit('set', key, undefined)
  else emit('patch', { device: { ...props.device, [key]: names } })
}

/** Moving between UDP and a broker: the address and the options of the other go. */
function heardOn(next: 'udp' | 'broker') {
  if (next === via.value) return
  const device = { ...props.device }
  for (const k of next === 'broker' ? ['interface', 'discovery'] : ['topics', 'username', 'password', 'client_id', 'tls_ca', 'keep_alive']) delete device[k]
  emit('patch', { pubsubVia: next === 'udp' ? undefined : next, host: '', port: undefined, device })
}

const asks = computed(() => props.device.discovery !== false)

/** Metadata given by hand, as JSON: kept as typed until it parses. */
const datasetsText = ref(props.device.datasets === undefined ? '' : JSON.stringify(props.device.datasets, null, 2))
const datasetsProblem = ref('')
function setDatasets(text: string) {
  datasetsText.value = text
  datasetsProblem.value = ''
  if (!text.trim()) {
    emit('set', 'datasets', undefined)
    return
  }
  try {
    const parsed = JSON.parse(text)
    if (!Array.isArray(parsed)) throw new Error('give a list, [ ... ], of data sets')
    emit('patch', { device: { ...props.device, datasets: parsed } })
  } catch (e) {
    datasetsProblem.value = `Not saved: ${e instanceof Error ? e.message : String(e)}`
  }
}
const DATASETS_EXAMPLE = '[{ "publisher": 7, "writer": 1, "name": "Press", "fields": [{ "name": "Temp", "type": "Double", "unit": "°C" }, "Count"] }]'
</script>

<template>
  <template v-if="!more">
    <div class="form-group">
      <label class="form-label">Heard on</label>
      <div class="pb-seg" role="radiogroup" aria-label="Heard on">
        <button type="button" role="radio" :class="{ on: via === 'udp' }" :aria-checked="via === 'udp'" @click="heardOn('udp')">UDP</button>
        <button type="button" role="radio" :class="{ on: via === 'broker' }" :aria-checked="via === 'broker'" @click="heardOn('broker')">An MQTT broker</button>
      </div>
    </div>
    <div class="pair">
      <div class="form-group grow">
        <label class="form-label" for="ps-host">{{ via === 'broker' ? "The broker's address" : 'The multicast group, or this computer' }}</label>
        <input id="ps-host" class="input" :placeholder="via === 'broker' ? 'localhost or mqtts://broker.local' : '239.0.0.1'" spellcheck="false" :value="connection.host ?? ''" @input="emit('patch', { host: ($event.target as HTMLInputElement).value.trim() })" />
      </div>
      <div class="form-group port">
        <label class="form-label" for="ps-port">Port</label>
        <input id="ps-port" class="input" inputmode="numeric" :placeholder="via === 'broker' ? '1883' : '4840'" :value="connection.port ?? ''" @input="emit('patch', { port: Number(($event.target as HTMLInputElement).value) || undefined })" />
      </div>
    </div>
    <p class="form-hint below">{{ via === 'broker'
      ? 'UADP or JSON messages on the topics below, opcua/# unless given. The metadata publishers put on the broker names and types their fields.'
      : 'The group the publishers send to, as their WriterGroup says (opc.udp://239.0.0.1:4840 is common), joined on every network unless one is given below; or 0.0.0.0 for messages sent to this computer. A new publisher is asked for its metadata, so its fields arrive by name.' }}</p>
    <div v-if="via === 'udp'" class="form-group">
      <label class="form-label" for="ps-if">Network, by this computer's address on it</label>
      <input id="ps-if" class="input" placeholder="every one" spellcheck="false" :value="shown('interface')" @input="emit('set', 'interface', ($event.target as HTMLInputElement).value)" />
    </div>
    <div v-else class="form-group">
      <label class="form-label" for="ps-topics">Topics</label>
      <input id="ps-topics" class="input" placeholder="opcua/#" spellcheck="false" :value="listOf('topics')" @input="setList('topics', ($event.target as HTMLInputElement).value)" />
      <p class="form-hint">Topic filters, with commas between. The publisher comes from the topic, opcua/json/data/&lt;publisher&gt;/..., when the message does not name one.</p>
    </div>
  </template>

  <template v-else>
    <div class="form-group">
      <label class="form-label" for="ps-pubs">Publishers</label>
      <input id="ps-pubs" class="input" placeholder="every one heard" spellcheck="false" :value="listOf('publishers')" @input="setList('publishers', ($event.target as HTMLInputElement).value)" />
      <p class="form-hint">Publisher ids, with commas between: only these come in.</p>
    </div>
    <div v-if="via === 'udp'" class="writes">
      <div>
        <b>Ask a publisher for its metadata</b>
        <small>A new writer is asked for its fields' names and types, and its values wait a moment for the answer. Off: fields without metadata come by number, field0 and on.</small>
      </div>
      <button type="button" class="pb-switch" role="switch" :aria-checked="asks" aria-label="Ask a publisher for its metadata" @click="emit('set', 'discovery', asks ? false : undefined)" />
    </div>
    <div class="form-group">
      <label class="form-label" for="ps-stale">In doubt after silence of, ms</label>
      <input id="ps-stale" class="input" inputmode="numeric" placeholder="three times its interval" :value="shown('stale_ms')" @input="emit('set', 'stale_ms', ($event.target as HTMLInputElement).value, true)" />
      <p class="form-hint">A data set not heard for this long has its values marked uncertain until it is heard again; 0 never.</p>
    </div>
    <div class="form-group">
      <label class="form-label" for="ps-datasets">Metadata for publishers that send none</label>
      <textarea id="ps-datasets" class="input mono" rows="4" spellcheck="false" :placeholder="DATASETS_EXAMPLE" :value="datasetsText" @change="setDatasets(($event.target as HTMLTextAreaElement).value)" />
      <p class="form-hint">Each data set by its publisher and writer id, with its fields in order. RawData messages need it, as they carry no types; a type is an OPC UA built-in type name.</p>
      <p v-if="datasetsProblem" class="form-hint" style="color: var(--color-error)">{{ datasetsProblem }}</p>
    </div>
  </template>
</template>

<style scoped>
.pair { display: flex; flex-wrap: wrap; gap: 0 var(--sp3); }
.pair > .form-group { flex: 1; min-width: 140px; }
.pair > .grow { flex: 3; }
.pair > .port { flex: 1; max-width: 120px; min-width: 90px; }
.below { margin: calc(-1 * var(--sp2)) 0 var(--sp4); }
.mono { font-family: var(--font-mono); font-size: 12px; }
.writes { display: flex; align-items: center; gap: var(--sp3); margin-bottom: var(--sp4); padding: var(--sp3) 0; border-top: 1.5px solid var(--seam); border-bottom: 1.5px solid var(--seam); }
.writes > div { flex: 1; display: flex; flex-direction: column; gap: 2px; }
.writes b { font: 700 14px/1.3 var(--font-body); color: var(--ink); }
.writes small { font: 500 12px/1.4 var(--font-body); color: var(--pencil); }
</style>
