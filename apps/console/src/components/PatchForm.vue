<script setup lang="ts">
// A patch: this control drives that address, shaped like this. Saved as an
// ordinary rule (on change, pass the value on), so it shows in the list
// and in the rules file like any other.
import { computed, onUnmounted, ref } from 'vue'
import { learn, type Learning } from '../lib/learn'
import { sentence, type Rule } from '../lib/rules'

const props = defineProps<{ taken: string[] }>()
const emit = defineEmits<{ save: [rule: Rule]; cancel: [] }>()

const from = ref('')
const to = ref('')
const shape = ref<'same' | 'range' | 'switch' | 'invert'>('same')
const inLow = ref(0)
const inHigh = ref(1)
const outLow = ref(0)
const outHigh = ref(255)
const line = ref(0.5)

const learning = ref<'' | 'quiet' | 'listening'>('')
const learnNote = ref('')
let session: Learning | null = null
function startLearn(which: 'from' | 'to') {
  session?.cancel()
  learnNote.value = ''
  learning.value = 'quiet'
  session = learn({
    listening: () => (learning.value = 'listening'),
    picked: (address) => {
      learning.value = ''
      if (which === 'from') from.value = address
      else to.value = address
    },
    failed: (why) => {
      learning.value = ''
      learnNote.value = why
    },
  })
}
function stopLearn() {
  session?.cancel()
  learning.value = ''
}
onUnmounted(() => session?.cancel())

const rule = computed<Rule>(() => {
  const source = from.value.trim()
  const target = to.value.trim()
  const span = inHigh.value - inLow.value
  const factor = span ? (outHigh.value - outLow.value) / span : 1
  const transform =
    shape.value === 'range' ? { type: 'scale' as const, factor: round(factor), offset: round(outLow.value - inLow.value * factor) }
    : shape.value === 'switch' ? { type: 'threshold' as const, value: line.value }
    : shape.value === 'invert' ? { type: 'invert' as const, min: inLow.value, max: inHigh.value }
    : undefined
  let id = `patch${slug(target) || '-new'}`
  for (let n = 2; props.taken.includes(id); n++) id = `patch${slug(target)}-${n}`
  return {
    id,
    name: `Patch ${source} to ${target}`,
    trigger: { type: 'on_change', pattern: source || '/' },
    actions: [{ type: 'set_from_trigger', address: target || '/', ...(transform ? { transform } : {}) }],
  }
})
const round = (n: number) => Math.round(n * 1e6) / 1e6
const slug = (a: string) => a.replace(/[^A-Za-z0-9]+/g, '-').replace(/-+$/, '').toLowerCase()
const ready = computed(() => from.value.trim().startsWith('/') && to.value.trim().startsWith('/') && from.value.trim() !== to.value.trim())
const outRange = computed(() => shape.value === 'range' && inHigh.value === inLow.value)
</script>

<template>
  <form class="card stack" style="gap: 12px; box-shadow: 4px 4px 0 var(--sh)" @submit.prevent="ready && !outRange && emit('save', rule)">
    <span class="lbl">New patch</span>
    <p class="dim" style="margin: 0; font-size: 13px">One control drives another address. Saved as a rule, so it is live at once and shows in the list.</p>

    <div class="row" style="gap: 8px; align-items: flex-end">
      <label class="field" style="flex: 1 1 240px">
        <span class="lbl">This control</span>
        <input v-model="from" class="in m" placeholder="/osc/fader/1" spellcheck="false" required />
      </label>
      <button type="button" class="btn sm" :disabled="!!learning" @click="startLearn('from')">Learn</button>
    </div>
    <div class="row" style="gap: 8px; align-items: flex-end">
      <label class="field" style="flex: 1 1 240px">
        <span class="lbl">Drives</span>
        <input v-model="to" class="in m" placeholder="/lights/master" spellcheck="false" required />
      </label>
      <button type="button" class="btn sm" :disabled="!!learning" @click="startLearn('to')">Learn</button>
    </div>
    <div v-if="learning" class="banner" role="status">
      <span v-if="learning === 'quiet'">Noting what is already moving. Keep still for a moment.</span>
      <span v-else><b>Move the control now.</b> The first address that moves twice is picked.</span>
      <button type="button" class="btn sm" @click="stopLearn">Stop</button>
    </div>
    <p v-if="learnNote" class="error" style="margin: 0">{{ learnNote }}</p>

    <fieldset class="stack box">
      <legend class="lbl">Shaped</legend>
      <label class="row" style="gap: 6px"><input v-model="shape" type="radio" value="same" /> as it is</label>
      <label class="row" style="gap: 6px"><input v-model="shape" type="radio" value="range" /> from one range to another</label>
      <div v-if="shape === 'range'" class="row" style="gap: 6px; padding-left: 22px">
        <input v-model.number="inLow" type="number" step="any" class="in" style="width: 90px" aria-label="Input low" />
        <span class="dim">to</span>
        <input v-model.number="inHigh" type="number" step="any" class="in" style="width: 90px" aria-label="Input high" />
        <span class="dim">becomes</span>
        <input v-model.number="outLow" type="number" step="any" class="in" style="width: 90px" aria-label="Output low" />
        <span class="dim">to</span>
        <input v-model.number="outHigh" type="number" step="any" class="in" style="width: 90px" aria-label="Output high" />
      </div>
      <p v-if="outRange" class="error" style="margin: 0 0 0 22px">The input range needs two different ends.</p>
      <label class="row" style="gap: 6px"><input v-model="shape" type="radio" value="switch" /> as on or off</label>
      <div v-if="shape === 'switch'" class="row" style="gap: 6px; padding-left: 22px">
        <span class="dim">on when over</span>
        <input v-model.number="line" type="number" step="any" class="in" style="width: 90px" aria-label="Line" />
      </div>
      <label class="row" style="gap: 6px"><input v-model="shape" type="radio" value="invert" /> upside down</label>
      <div v-if="shape === 'invert'" class="row" style="gap: 6px; padding-left: 22px">
        <span class="dim">between</span>
        <input v-model.number="inLow" type="number" step="any" class="in" style="width: 90px" aria-label="Low" />
        <span class="dim">and</span>
        <input v-model.number="inHigh" type="number" step="any" class="in" style="width: 90px" aria-label="High" />
      </div>
    </fieldset>

    <p v-if="ready" class="dim" style="margin: 0; font-size: 13px">{{ sentence(rule) }}</p>
    <div class="row" style="gap: 8px">
      <button class="btn p" type="submit" :disabled="!ready || outRange">Patch it</button>
      <button class="btn" type="button" @click="emit('cancel')">Cancel</button>
    </div>
  </form>
</template>

<style scoped>
.box { border: 1.5px solid var(--hair); padding: 10px; gap: 8px; margin: 0; }
.box legend { padding: 0 4px; }
</style>
