<script setup lang="ts">
// Look through the device (an OPC UA server, a Logix controller, a BACnet
// device) and pick points from what it holds, instead of typing node ids
// or tag names. The bridge service connects with the settings the form
// has now, so a wrong address or slot shows here before anything is saved.
import { computed, onMounted, ref } from 'vue'
import { accessWords, ordered, shownValue, type Browsed, type Found } from '../../lib/browse'
import { deviceNoun } from '../../lib/industrial'
import type { Connection } from '../../lib/types'

const props = defineProps<{ connection: Partial<Connection>; have: string[] }>()
const emit = defineEmits<{ add: [found: Found[]]; close: [] }>()

interface Step {
  at?: string
  label: string
}
const protocol = computed(() => String(props.connection.protocol || props.connection.type))
const noun = computed(() => deviceNoun(protocol.value))
const trail = ref<Step[]>([{ label: protocol.value === 'logix' ? 'Controller' : protocol.value === 'ads' ? 'PLC' : protocol.value === 'mbus' ? 'Bus' : protocol.value === 'canopen' ? 'Network' : 'Objects' }])
const result = ref<Browsed | null>(null)
const problem = ref('')
const looking = ref(false)
const picked = ref<Set<string>>(new Set())

const have = computed(() => new Set(props.have))
const found = computed(() => ordered(result.value?.found ?? []))
const variables = computed(() => found.value.filter((f) => f.class === 'variable' && !have.value.has(f.source)))
const all = computed(() => variables.value.length > 0 && variables.value.every((f) => picked.value.has(f.source)))

async function look(at?: string) {
  const api = window.clasp
  looking.value = true
  problem.value = ''
  picked.value = new Set()
  try {
    if (!api?.browseDevice) throw new Error('Looking through a device needs the desktop app')
    // A plain copy: the form's reactive values do not cross to electron.
    const answer = await api.browseDevice(JSON.parse(JSON.stringify(props.connection)), at)
    if (!answer.success) throw new Error(answer.error)
    result.value = answer.data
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
  <div class="browser">
    <div class="bar">
      <nav class="crumbs" :aria-label="`Where on the ${noun}`">
        <template v-for="(s, i) in trail" :key="i">
          <span v-if="i" class="sep">/</span>
          <button v-if="i < trail.length - 1" type="button" class="pb-btn quiet small" @click="back(i)">{{ s.label }}</button>
          <b v-else>{{ s.label }}</b>
        </template>
      </nav>
      <button type="button" class="pb-btn quiet small" :disabled="looking" @click="look(where)">Look again</button>
      <button type="button" class="pb-btn quiet small" @click="emit('close')">Close</button>
    </div>

    <p v-if="problem" class="problem">{{ problem }}</p>
    <p v-else-if="looking" class="note">Looking...</p>
    <template v-else-if="result">
      <p v-if="!found.length" class="note">Nothing here.</p>
      <div v-else class="scroll">
        <table>
          <thead>
            <tr>
              <th scope="col" class="pick"><input type="checkbox" :checked="all" :disabled="!variables.length" aria-label="Pick every value here" @change="toggleAll" /></th>
              <th scope="col">Name</th><th scope="col">Type</th><th scope="col">Now</th><th scope="col">Access</th><th scope="col" />
            </tr>
          </thead>
          <tbody>
            <tr v-for="f in found" :key="f.source">
              <td class="pick">
                <input v-if="f.class === 'variable'" type="checkbox" :checked="picked.has(f.source) || have.has(f.source)" :disabled="have.has(f.source)" :aria-label="`Pick ${f.name}`" @change="toggle(f)" />
              </td>
              <td :title="f.description ?? f.source">
                <button v-if="f.class !== 'variable'" type="button" class="link" @click="open(f)">{{ f.label ?? f.name }}/</button>
                <span v-else class="code">{{ f.label ?? f.name }}</span>
                <small v-if="have.has(f.source)"> a point already</small>
              </td>
              <td class="dim">{{ f.class === 'variable' ? (f.data_type ?? '') : f.class }}</td>
              <td class="code">{{ shownValue(f.value) }}{{ f.unit ? ` ${f.unit}` : '' }}</td>
              <td class="dim">{{ f.class === 'variable' ? accessWords(f) : '' }}</td>
              <td class="end">
                <button v-if="f.class === 'variable' && f.opens" type="button" class="pb-btn quiet small" @click="open(f)">Inside</button>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
      <p v-if="result.more" class="note">There is more here than the first 1000 shown.</p>
      <div class="bar">
        <button type="button" class="pb-btn primary small" :disabled="!picked.size" @click="add">Add {{ picked.size || '' }} point{{ picked.size === 1 ? '' : 's' }}</button>
        <span class="note">{{ protocol === 'mbus' ? 'Added read only, in the unit the gateway gives the quantity: change it in the table for another.' : 'Added read only. Make one readwrite to send to it.' }}</span>
      </div>
    </template>
  </div>
</template>

<style scoped>
.browser { display: flex; flex-direction: column; gap: var(--sp2); padding: var(--sp3); border: 1.5px solid var(--rule); border-radius: var(--r-ctl); background: var(--paper); }
.bar { display: flex; align-items: center; gap: var(--sp2); flex-wrap: wrap; }
.crumbs { display: flex; align-items: center; gap: var(--sp1); flex: 1; flex-wrap: wrap; font: 700 13px/1.3 var(--font-code); color: var(--ink); }
.sep { color: var(--pencil); }
.scroll { max-height: 320px; overflow: auto; border: 1.5px solid var(--seam); border-radius: var(--r-sm); background: var(--leaf); }
table { width: 100%; border-collapse: collapse; }
th { position: sticky; top: 0; background: var(--leaf-shade); padding: 4px 8px; text-align: left; font: 700 11px/1.3 var(--font-body); color: var(--graphite); }
td { padding: 4px 8px; border-top: 1px solid var(--seam); font: 500 12px/1.35 var(--font-body); color: var(--ink); }
.pick { width: 28px; }
.code { font-family: var(--font-code); }
.dim, small { color: var(--pencil); }
.end { text-align: right; }
.link { background: none; border: 0; padding: 0; color: var(--verdigris-deep); font: 600 12px/1.3 var(--font-code); text-decoration: underline; cursor: pointer; }
.note { margin: 0; font: 500 12px/1.4 var(--font-body); color: var(--pencil); }
.problem { margin: 0; padding: var(--sp2) var(--sp3); border-radius: var(--r-ctl); background: var(--ember-wash); color: var(--ember); font: 600 13px/1.4 var(--font-body); }
</style>
