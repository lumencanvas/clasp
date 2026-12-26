<script setup lang="ts">
// Make a recipe: pick (or set up) the two devices, then add its jacks and
// cables in one step, which one undo takes back.
import { computed, ref } from 'vue'
import type { Recipe, RecipeEnd } from '../../lib/recipes'
import { usePatch, TEST, type Device } from '../../composables/usePatch'
import { useNotifications } from '../../composables/useNotifications'
import { CATEGORIES } from '../../lib/catalog'
import { STUDIO, endpointOn, sameEndpoint, type Jack, type Side } from '../../lib/patch-model'
import Sheet from './Sheet.vue'

const props = defineProps<{ recipe: Recipe; chosen: { in?: string; out?: string } }>()
const emit = defineEmits<{ setup: [category: string, side: Side]; close: [] }>()

const { inputs, outputs, addExtra, addJack, connect, reshape, together, findJack } = usePatch()
const { notify } = useNotifications()

function fits(end: RecipeEnd, side: Side): Device[] {
  const list = side === 'in' ? inputs.value : outputs.value
  return list.filter((d) => end.protocols.includes(d.protocol as any) || (d.protocol === 'clasp' && end.protocols.includes('studio')))
}

const builtIn = (end: RecipeEnd) => end.protocols.includes('test') || end.protocols.includes('studio')
const inChoices = computed(() => fits(props.recipe.input, 'in'))
const outChoices = computed(() => fits(props.recipe.output, 'out'))
const pickIn = ref(props.chosen.in ?? inChoices.value[0]?.id ?? '')
const pickOut = ref(props.chosen.out ?? outChoices.value[0]?.id ?? '')
const categoryName = (id: string) => CATEGORIES.find((c) => c.id === id)?.title ?? id

function pick(side: Side, id: string) {
  if (side === 'in') pickIn.value = id
  else pickOut.value = id
}

const ready = computed(() => (builtIn(props.recipe.input) || pickIn.value) && (builtIn(props.recipe.output) || pickOut.value))

function addJacks(device: Device | undefined, id: string, side: Side, end: RecipeEnd): Jack[] {
  if (id === TEST) return findJack(TEST, 'in', 't0') ? ['t0', 't1', 't2'].map((j) => findJack(TEST, 'in', j)!) : []
  // A jack the device already has on the same endpoint is used again.
  const have = device?.jacks ?? []
  return end.jacks.map((t) => {
    const endpoint = endpointOn(device?.connection ?? null, side, t.endpoint)
    return have.find((j) => sameEndpoint(j.endpoint, endpoint)) ?? addJack(id, side, { ...t, endpoint })
  })
}

function make() {
  const made = together(() => build())
  const r = props.recipe
  notify(`Made ${r.from} to ${r.to}: ${made} ${made === 1 ? 'cable' : 'cables'}`, 'success')
  emit('close')
}

/** Adds the recipe's devices, jacks and cables; returns how many cables. */
function build(): number {
  const r = props.recipe
  let inId = pickIn.value
  let outId = pickOut.value
  if (r.input.protocols.includes('test')) { addExtra(TEST, 'in'); inId = TEST }
  if (r.input.protocols.includes('studio') && !inId) { addExtra(STUDIO, 'in'); inId = STUDIO }
  if (r.output.protocols.includes('studio') && !outId) { addExtra(STUDIO, 'out'); outId = STUDIO }
  const inDevice = inputs.value.find((d) => d.id === inId)
  const outDevice = outputs.value.find((d) => d.id === outId)
  const ins = addJacks(inDevice, inId, 'in', r.input)
  const outs = addJacks(outDevice, outId, 'out', r.output)
  let made = 0
  for (const [i, o, shape] of r.cables) {
    if (!ins[i] || !outs[o]) continue
    const cable = connect([inId, ins[i].id], [outId, outs[o].id], true)
    if (!cable) continue
    made++
    if (shape) reshape(cable.id, (route) => { route.shape = { ...route.shape!, ...shape } })
  }
  return made
}
</script>

<template>
  <Sheet :title="`${recipe.from} to ${recipe.to}`" :subtitle="recipe.blurb" @close="emit('close')">
    <div class="ends">
      <div v-for="side in (['in', 'out'] as Side[])" :key="side" class="end">
        <h3>{{ side === 'in' ? 'From' : 'To' }}</h3>
        <template v-if="builtIn(side === 'in' ? recipe.input : recipe.output)">
          <p class="fixed">{{ (side === 'in' ? recipe.input : recipe.output).protocols.includes('test') ? 'Test signals, built in' : 'The Studio' }}</p>
        </template>
        <template v-else>
          <select v-if="(side === 'in' ? inChoices : outChoices).length" class="pb-select" :value="side === 'in' ? pickIn : pickOut" @change="pick(side, ($event.target as HTMLSelectElement).value)" :aria-label="side === 'in' ? 'From' : 'To'">
            <option v-for="d in (side === 'in' ? inChoices : outChoices)" :key="d.id" :value="d.id">{{ d.name }}</option>
          </select>
          <p v-else class="none">Nothing that fits yet.</p>
          <button class="pb-btn small" @click="emit('setup', (side === 'in' ? recipe.input : recipe.output).category, side)">
            Set up {{ (side === 'in' ? inChoices : outChoices).length ? 'another' : 'one' }}: {{ categoryName((side === 'in' ? recipe.input : recipe.output).category).toLowerCase() }}
          </button>
        </template>
      </div>
    </div>
    <p class="pb-hint">It adds {{ recipe.input.jacks.length || 3 }} inputs, {{ recipe.output.jacks.length }} targets and {{ recipe.cables.length }} cables. Undo takes it all back.</p>
    <template #footer>
      <button class="pb-btn" @click="emit('close')">Cancel</button>
      <button class="pb-btn primary" :disabled="!ready" @click="make">Make it</button>
    </template>
  </Sheet>
</template>

<style scoped>
.ends { display: grid; grid-template-columns: 1fr 1fr; gap: var(--sp4); margin-bottom: var(--sp4); }
.end { display: flex; flex-direction: column; gap: var(--sp2); padding: var(--sp3); border: 1.5px solid var(--rule); border-radius: var(--r-card); background: var(--leaf); }
h3 { font: 600 15px/1 var(--font-display); }
.fixed, .none { color: var(--graphite); font: 600 13px/1.4 var(--font-body); }
</style>
