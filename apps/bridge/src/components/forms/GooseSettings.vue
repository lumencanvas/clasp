<script setup lang="ts">
// GOOSE's own settings, for the industrial form: the network interface the
// station bus reaches this computer on, or a capture file played in its
// place, and the points from the station's SCD file with each stream's
// address. With `more`, what goes under More settings: how long a stream
// may stay unheard at the start, how long a look listens, and the streams'
// addresses as JSON. GOOSE is listened to, never sent.
import { computed, ref } from 'vue'
import type { Connection } from '../../lib/types'
import type { PointConfig } from '../../lib/points'
import { mergeGooseStreams, mergeSclPoints } from '../../lib/scl'

const props = defineProps<{ connection: Connection; device: Record<string, unknown>; points: PointConfig[]; more?: boolean }>()
// A change of several fields goes as one patch: one emit each would build
// on the same connection, and the last would undo the others.
const emit = defineEmits<{
  patch: [change: Partial<Connection>]
  set: [key: string, value: string | number | boolean | undefined, numeric?: boolean]
}>()

const shown = (key: string) => (props.device[key] === undefined ? '' : String(props.device[key]))
const simulation = computed(() => props.device.simulation === true)

const ied = ref('')
const said = ref('')
const problem = ref('')

/** The station's SCD (or an IED's file), read by the bridge service into points and streams. */
async function loadScl(event: Event) {
  const input = event.target as HTMLInputElement
  const file = input.files?.[0]
  input.value = ''
  if (!file) return
  said.value = ''
  problem.value = ''
  const read = window.clasp?.sclPoints
  if (!read) {
    problem.value = 'Reading an SCL file needs the desktop app.'
    return
  }
  const answer = await read(await file.text(), ied.value.trim() || undefined, 'iec61850-goose')
  if (!answer.success) {
    problem.value = answer.error
    return
  }
  const streams = mergeGooseStreams(props.device.streams, answer.options?.streams)
  emit('patch', { points: mergeSclPoints(props.points, answer.points), device: { ...props.device, streams } })
  streamsText.value = JSON.stringify(streams, null, 2)
  const n = answer.points.length
  const s = Array.isArray(answer.options?.streams) ? answer.options.streams.length : 0
  said.value = `${file.name}: ${n} member${n === 1 ? '' : 's'} of ${s} GOOSE stream${s === 1 ? '' : 's'}.`
}

/** The streams' addresses as typed: kept until they parse. */
const streamsText = ref(props.device.streams === undefined ? '' : JSON.stringify(props.device.streams, null, 2))
const streamsProblem = ref('')
function setStreams(text: string) {
  streamsText.value = text
  streamsProblem.value = ''
  if (!text.trim()) {
    emit('set', 'streams', undefined)
    return
  }
  try {
    const parsed = JSON.parse(text)
    if (!Array.isArray(parsed)) throw new Error('give a list, [ ... ], of streams')
    emit('patch', { device: { ...props.device, streams: parsed } })
  } catch (e) {
    streamsProblem.value = `Not saved: ${e instanceof Error ? e.message : String(e)}`
  }
}
const STREAMS_EXAMPLE = '[{ "gocb": "LD0/LLN0$GO$gcbTrip", "mac": "01-0C-CD-01-00-01", "appid": "0001", "conf_rev": 1 }]'
</script>

<template>
  <template v-if="!more">
    <div class="pair">
      <div class="form-group grow">
        <label class="form-label" for="go-if">The network interface</label>
        <input id="go-if" class="input" placeholder="eth0" spellcheck="false" :value="connection.host ?? ''" @input="emit('patch', { host: ($event.target as HTMLInputElement).value.trim() })" />
      </div>
    </div>
    <p class="form-hint below">The port the station bus reaches this computer on: one on the IEDs' VLAN, or one the switch mirrors it to. Listening to Ethernet takes the bridge service running as root or with CAP_NET_RAW on Linux, or read access to /dev/bpf on a Mac (Wireshark's ChmodBPF gives it).</p>
    <div class="form-group">
      <label class="form-label" for="go-capture">Or play a capture file</label>
      <input id="go-capture" class="input" placeholder="/path/to/station.pcap" spellcheck="false" :value="shown('capture')" @input="emit('set', 'capture', ($event.target as HTMLInputElement).value)" />
      <p class="form-hint">A pcap file on this computer, played at its recorded pace in place of the interface, over and over: to try the points away from the substation. Save a pcapng from Wireshark as pcap.</p>
    </div>
    <div class="pair">
      <div class="form-group">
        <label class="form-label">SCL file</label>
        <label class="pb-btn small">Load an SCL file<input type="file" accept=".scd,.cid,.icd,.iid,.xml" style="display: none" @change="loadScl" /></label>
      </div>
      <div class="form-group">
        <label class="form-label" for="go-ied">IED in the file</label>
        <input id="go-ied" v-model="ied" class="input" placeholder="every one" spellcheck="false" />
      </div>
    </div>
    <p class="form-hint below">{{ said }} Loading the station's SCD puts every GOOSE data set's members in the points, with their quality, and each stream's address and confRev under More settings; points already there keep what you set.</p>
    <p v-if="problem" class="form-hint" style="color: var(--color-error)">{{ problem }}</p>
    <div class="writes">
      <div>
        <b>Take simulated GOOSE</b>
        <small>A test set's simulated stream is taken in place of the real one, its values uncertain. Off: simulated frames are ignored, as an IED in service does.</small>
      </div>
      <button type="button" class="pb-switch" role="switch" :aria-checked="simulation" aria-label="Take simulated GOOSE" @click="emit('set', 'simulation', simulation ? undefined : true)" />
    </div>
  </template>
  <template v-else>
    <div class="pair">
      <div class="form-group">
        <label class="form-label" for="go-wait">Bad if unheard at the start for, ms</label>
        <input id="go-wait" class="input" inputmode="numeric" placeholder="10000" :value="shown('wait_ms')" @input="emit('set', 'wait_ms', ($event.target as HTMLInputElement).value, true)" />
      </div>
      <div class="form-group">
        <label class="form-label" for="go-browse">Listen for streams for, ms</label>
        <input id="go-browse" class="input" inputmode="numeric" placeholder="5000" :value="shown('browse_ms')" @input="emit('set', 'browse_ms', ($event.target as HTMLInputElement).value, true)" />
      </div>
    </div>
    <p class="form-hint below">Once heard, a stream silent for longer than its last frame's time allowed to live makes its points bad, with the reason under _quality.</p>
    <div class="form-group">
      <label class="form-label" for="go-streams">Streams</label>
      <textarea id="go-streams" class="input mono" rows="4" spellcheck="false" :placeholder="STREAMS_EXAMPLE" :value="streamsText" @change="setStreams(($event.target as HTMLTextAreaElement).value)" />
      <p class="form-hint">Each control block's multicast address, APPID and confRev, as the SCD file gives them; a stream not listed is learned from its first frame, and a confRev that differs makes its points bad.</p>
      <p v-if="streamsProblem" class="form-hint" style="color: var(--color-error)">{{ streamsProblem }}</p>
    </div>
  </template>
</template>

<style scoped>
.pair { display: flex; flex-wrap: wrap; gap: 0 var(--sp3); }
.pair > .form-group { flex: 1; min-width: 140px; }
.pair > .grow { flex: 3; }
.below { margin: calc(-1 * var(--sp2)) 0 var(--sp4); }
.mono { font-family: var(--font-mono); font-size: 12px; }
.writes { display: flex; align-items: center; gap: var(--sp3); margin-bottom: var(--sp4); padding: var(--sp3) 0; border-top: 1.5px solid var(--seam); border-bottom: 1.5px solid var(--seam); }
.writes > div { flex: 1; display: flex; flex-direction: column; gap: 2px; }
.writes b { font: 700 14px/1.3 var(--font-body); color: var(--ink); }
.writes small { font: 500 12px/1.4 var(--font-body); color: var(--pencil); }
</style>
