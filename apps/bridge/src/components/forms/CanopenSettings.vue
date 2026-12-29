<script setup lang="ts">
// A CANopen network's own settings, for the industrial form: the nodes'
// EDS file, whether the gateway starts the nodes and sends SYNC, and
// under More settings whether PDOs are taken and how long a node may take
// to answer. The bit rate and the adapter are the CAN bus's, in the form.
import { computed, ref } from 'vue'

const props = defineProps<{ device: Record<string, unknown>; more?: boolean; serial?: boolean }>()
const emit = defineEmits<{ set: [key: string, value: string | number | boolean | undefined, numeric?: boolean] }>()

const shown = (key: string) => (props.device[key] === undefined ? '' : String(props.device[key]))

const edsName = ref('')
const edsProblem = ref('')

/** What an EDS file holds: its product and how many objects. */
function edsSummary(text: string): { product: string; objects: number } {
  const objects = (text.match(/^\s*\[[0-9A-Fa-f]{1,4}(sub[0-9A-Fa-f]+)?\]/gm) ?? []).length
  const product = text.match(/^\s*ProductName\s*=\s*(.+)$/m)?.[1]?.trim() ?? ''
  return { product, objects }
}

/** An EDS file, loaded: kept for the gateway, for the nodes' object names and types. */
async function loadEds(event: Event) {
  const input = event.target as HTMLInputElement
  const file = input.files?.[0]
  input.value = ''
  if (!file) return
  edsProblem.value = ''
  const text = await file.text()
  if (!edsSummary(text).objects) {
    edsProblem.value = `${file.name} has no objects: an EDS file lists them as sections such as [1000]`
    return
  }
  edsName.value = file.name
  emit('set', 'eds', text)
}

const edsSaid = computed(() => {
  const eds = props.device.eds
  if (eds && typeof eds === 'object') return `EDS files for nodes ${Object.keys(eds).join(', ')}, as the configuration gives them.`
  if (typeof eds !== 'string' || !eds.trim()) {
    return 'None yet. Without one, give objects by index (5 6041) and a type where the value is not unsigned; Browse lists what the nodes send in their PDOs.'
  }
  const { product, objects } = edsSummary(eds)
  const name = edsName.value || product
  return `${name ? name + ': ' : ''}${objects} objects. Points can name them, and take their types from it.`
})

const started = computed(() => props.device.start === true)
const pdos = computed(() => props.device.pdo !== false)
</script>

<template>
  <template v-if="!more">
    <div class="form-group">
      <label class="form-label">EDS file</label>
      <div style="display: flex; gap: 8px">
        <label class="pb-btn small">Load an EDS file<input type="file" accept=".eds,.dcf,.txt" style="display: none" @change="loadEds" /></label>
        <button v-if="device.eds" type="button" class="pb-btn small" @click="emit('set', 'eds', undefined)">Forget it</button>
      </div>
      <p class="form-hint">{{ edsSaid }} One file serves every node; the maker publishes it with the device.</p>
      <p v-if="edsProblem" class="form-hint" style="color: var(--color-error)">{{ edsProblem }}</p>
    </div>
    <div class="writes">
      <div>
        <b>Start the nodes</b>
        <small>Puts the nodes the points name in the operational state, so they send their PDOs, at the start and whenever one boots. Leave off when a PLC or another master runs the network.</small>
      </div>
      <button type="button" class="pb-switch" role="switch" :aria-checked="started" aria-label="Start the nodes" @click="emit('set', 'start', started ? undefined : true)" />
    </div>
    <div class="form-group">
      <label class="form-label" for="co-sync">Send SYNC every, ms</label>
      <input id="co-sync" class="input" inputmode="numeric" placeholder="never" :value="shown('sync_ms')" @input="emit('set', 'sync_ms', ($event.target as HTMLInputElement).value, true)" />
      <p class="form-hint">For nodes whose PDOs go out on SYNC. Leave it empty when something else on the network sends SYNC.</p>
    </div>
  </template>
  <template v-else>
    <div class="writes">
      <div>
        <b>Take objects from PDOs</b>
        <small>An object a PDO carries comes from the PDO as the node sends it, and is read with SDO when the PDO has not come. Off: every object is read with SDO.</small>
      </div>
      <button type="button" class="pb-switch" role="switch" :aria-checked="pdos" aria-label="Take objects from PDOs" @click="emit('set', 'pdo', pdos ? false : undefined)" />
    </div>
    <div class="pair">
      <div class="form-group">
        <label class="form-label" for="co-sdo">Wait for a node, ms</label>
        <input id="co-sdo" class="input" inputmode="numeric" placeholder="500" :value="shown('sdo_timeout_ms')" @input="emit('set', 'sdo_timeout_ms', ($event.target as HTMLInputElement).value, true)" />
      </div>
      <div v-if="serial" class="form-group">
        <label class="form-label" for="co-baud">Serial speed</label>
        <input id="co-baud" class="input" inputmode="numeric" placeholder="115200" :value="shown('serial_baud')" @input="emit('set', 'serial_baud', ($event.target as HTMLInputElement).value, true)" />
      </div>
    </div>
    <p class="form-hint below">How long a node may take to answer an SDO request; a node that does not makes its points bad until it answers again. The serial speed matters only for adapters that are not USB.</p>
  </template>
</template>

<style scoped>
.pair { display: flex; flex-wrap: wrap; gap: 0 var(--sp3); }
.pair > .form-group { flex: 1; min-width: 140px; }
.below { margin: calc(-1 * var(--sp2)) 0 var(--sp4); }
.writes { display: flex; align-items: center; gap: var(--sp3); margin-bottom: var(--sp4); padding: var(--sp3) 0; border-top: 1.5px solid var(--seam); border-bottom: 1.5px solid var(--seam); }
.writes > div { flex: 1; display: flex; flex-direction: column; gap: 2px; }
.writes b { font: 700 14px/1.3 var(--font-body); color: var(--ink); }
.writes small { font: 500 12px/1.4 var(--font-body); color: var(--pencil); }
</style>
