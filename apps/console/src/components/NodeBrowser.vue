<script setup lang="ts">
// Look through the device a bridge connects to (an OPC UA server, a Logix
// controller) and pick points from what it holds, instead of typing node
// ids or tag names. The relay
// connects out with the bridge's settings as they are in the form, so a
// wrong URL or password shows here before anything is saved.
import { computed, onMounted, ref } from 'vue'
import { api } from '../lib/api'
import { accessWords, ordered, shownValue, type Browsed, type Found } from '../lib/browse'
import type { HostedBridge } from '../lib/bridges'

// `device` is what it is called: server (OPC UA), controller (Logix),
// bus (M-Bus, whose meters are found with a search), network (CANopen,
// whose nodes are found by asking each node id) or publishers (OPC UA
// PubSub, heard for a few seconds). Without `pick` it only shows what is
// there: a PubSub gateway has no points, it brings in all it hears.
const props = withDefaults(defineProps<{ bridge: HostedBridge; have: string[]; device?: string; pick?: boolean }>(), { device: 'server', pick: true })
const emit = defineEmits<{ add: [found: Found[]]; close: [] }>()

interface Step {
  at?: string
  label: string
}
const trail = ref<Step[]>([{ label: props.device === 'controller' ? 'Controller' : props.device === 'bus' ? 'Bus' : props.device === 'network' ? 'Network' : props.device === 'publishers' ? 'Heard' : 'Objects' }])
const result = ref<Browsed | null>(null)
const problem = ref('')
const looking = ref(false)
const picked = ref<Set<string>>(new Set())

const have = computed(() => new Set(props.have))
const found = computed(() => ordered(result.value?.found ?? []))
const variables = computed(() => found.value.filter((f) => f.class === 'variable' && !have.value.has(f.source)))
const all = computed(() => variables.value.length > 0 && variables.value.every((f) => picked.value.has(f.source)))

async function look(at?: string) {
  looking.value = true
  problem.value = ''
  picked.value = new Set()
  try {
    result.value = await api.post<Browsed>('/bridge-browse', { bridge: props.bridge, at })
  } catch (e) {
    result.value = null
    problem.value = (e as Error).message
  } finally {
    looking.value = false
  }
}

function open(f: Found) {
  trail.value = [...trail.value, { at: f.source, label: f.label ?? f.name }]
  look(f.source)
}

function back(i: number) {
  trail.value = trail.value.slice(0, i + 1)
  look(trail.value[i].at)
}

function toggle(f: Found) {
  const next = new Set(picked.value)
  if (next.has(f.source)) next.delete(f.source)
  else next.add(f.source)
  picked.value = next
}

function toggleAll() {
  picked.value = all.value ? new Set() : new Set(variables.value.map((f) => f.source))
}

function add() {
  emit('add', found.value.filter((f) => picked.value.has(f.source)))
  picked.value = new Set()
}

const where = computed(() => trail.value[trail.value.length - 1].at)
onMounted(() => look())
</script>

<template>
  <div class="card stack" style="gap: 10px; padding: 12px">
    <div class="row" style="justify-content: space-between; gap: 8px; flex-wrap: wrap">
      <nav class="row crumbs" aria-label="Where on the device" style="gap: 4px; flex-wrap: wrap">
        <template v-for="(s, i) in trail" :key="i">
          <span v-if="i" class="dim">/</span>
          <button v-if="i < trail.length - 1" type="button" class="btn sm" @click="back(i)">{{ s.label }}</button>
          <b v-else class="m" style="font-size: 12px">{{ s.label }}</b>
        </template>
      </nav>
      <div class="row" style="gap: 6px">
        <button type="button" class="btn sm" :disabled="looking" @click="look(where)">Look again</button>
        <button type="button" class="btn sm" @click="emit('close')">Close</button>
      </div>
    </div>

    <p v-if="problem" class="error" style="margin: 0">{{ problem }}</p>
    <span v-else-if="looking" class="dim" style="font-size: 12px">{{ device === 'publishers' ? 'Listening...' : 'Looking...' }}</span>
    <template v-else-if="result">
      <span v-if="!found.length" class="dim" style="font-size: 12px">{{ device === 'publishers' ? 'Nothing heard. Is a publisher sending to this address, and does the firewall let UDP in?' : 'Nothing here.' }}</span>
      <div v-else style="overflow-x: auto; max-height: 420px; overflow-y: auto">
        <table class="t nodes">
          <thead>
            <tr>
              <th v-if="pick" scope="col" style="width: 28px"><input type="checkbox" :checked="all" :disabled="!variables.length" aria-label="Pick every variable here" @change="toggleAll" /></th>
              <th scope="col">Name</th><th scope="col">Type</th><th scope="col">Value now</th><th scope="col">Unit</th><th scope="col">Range</th><th scope="col">Access</th><th scope="col" />
            </tr>
          </thead>
          <tbody>
            <tr v-for="f in found" :key="f.source" :aria-selected="picked.has(f.source)">
              <td v-if="pick">
                <input v-if="f.class === 'variable'" type="checkbox" :checked="picked.has(f.source) || have.has(f.source)" :disabled="have.has(f.source)" :aria-label="`Pick ${f.name}`" @change="toggle(f)" />
              </td>
              <td :title="f.description ?? f.source">
                <button v-if="f.class !== 'variable'" type="button" class="link m" @click="open(f)">{{ f.label ?? f.name }}/</button>
                <span v-else class="m">{{ f.label ?? f.name }}</span>
                <span v-if="have.has(f.source)" class="dim" style="font-size: 11px"> (a point already)</span>
              </td>
              <td class="dim">{{ f.class === 'variable' ? (f.data_type ?? '') : f.class }}</td>
              <td class="m">{{ shownValue(f.value) }}</td>
              <td>{{ f.unit ?? '' }}</td>
              <td class="m">{{ f.range ? `${f.range[0]} to ${f.range[1]}` : '' }}</td>
              <td class="dim">{{ f.class === 'variable' ? accessWords(f) : '' }}</td>
              <td style="text-align: right">
                <button v-if="f.class === 'variable' && f.opens" type="button" class="btn sm" @click="open(f)">Inside</button>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
      <span v-if="result.more" class="dim" style="font-size: 12px">There is more here than the first 1000 shown.</span>
      <span v-if="!pick" class="dim" style="font-size: 12px">Every field heard is brought in as it is here, under the namespace, read only.</span>
      <div v-else class="row" style="gap: 8px; flex-wrap: wrap">
        <button type="button" class="btn sm p" :disabled="!picked.size" @click="add">Add {{ picked.size || '' }} point{{ picked.size === 1 ? '' : 's' }}</button>
        <span class="dim" style="font-size: 12px">{{ device === 'bus' ? 'Points are added read only, with the unit the gateway gives the quantity: change it in the table for another.' : `Points are added read only${device === 'server' ? ', with the unit and range the server gives' : ''}. Make one readwrite in the table to write to it.` }}</span>
      </div>
    </template>
  </div>
</template>

<style scoped>
.nodes td { padding: 5px 8px; font-size: 12px; }
.nodes th { font-size: 11px; }
.link { background: none; border: 0; padding: 0; color: var(--teal); cursor: pointer; text-decoration: underline; font-size: 12px; }
.crumbs .btn.sm { min-height: 26px; }
</style>
