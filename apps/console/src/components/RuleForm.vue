<script setup lang="ts">
// Edit one rule: a form for the common shapes, or the JSON the rules file
// holds for anything else. Saving goes through the same parser as the file.
import { computed, ref, watch } from 'vue'
import { opNames, sentence, type Rule, type RuleAction, type Trigger } from '../lib/rules'

const props = defineProps<{ rule: Rule; isNew: boolean }>()
const emit = defineEmits<{ save: [rule: Rule]; cancel: [] }>()

// A plain copy: structuredClone refuses Vue's reactive proxies.
const copy = <T,>(v: T): T => JSON.parse(JSON.stringify(v))

const draft = ref<Rule>(copy(props.rule))
const asJson = ref(false)
const text = ref('')
const jsonError = ref('')
watch(
  () => props.rule,
  (r) => {
    draft.value = copy(r)
    text.value = JSON.stringify(r, null, 2)
  },
  { immediate: true },
)

/** The JSON as a rule the form can show, or why not. */
function fromText(): Rule | string {
  let parsed: unknown
  try {
    parsed = JSON.parse(text.value)
  } catch (e) {
    return (e as Error).message
  }
  const r = parsed as Partial<Rule> | null
  if (!r || typeof r !== 'object') return 'A rule is a JSON object.'
  if (!r.trigger || typeof r.trigger !== 'object' || typeof r.trigger.type !== 'string') return 'The rule needs a trigger with a type.'
  if (!Array.isArray(r.actions) || r.actions.length === 0) return 'The rule needs at least one action.'
  return r as Rule
}

function toggleJson() {
  if (!asJson.value) {
    text.value = JSON.stringify(draft.value, null, 2)
    jsonError.value = ''
    asJson.value = true
    return
  }
  const r = fromText()
  if (typeof r === 'string') {
    jsonError.value = `${r} Fix it, or keep editing as JSON.`
    return
  }
  draft.value = r
  jsonError.value = ''
  asJson.value = false
}

/** A number field's value, or nothing when it is left empty. */
function num(e: Event): number | undefined {
  const v = (e.target as HTMLInputElement).value
  return v === '' ? undefined : Number(v)
}

function setLine(which: 'above' | 'below', e: Event) {
  const t = draft.value.trigger
  if (t.type === 'on_threshold') t[which] = num(e)
}

const triggerType = computed({
  get: () => draft.value.trigger.type,
  set: (type: Trigger['type']) => {
    const old = draft.value.trigger
    const where = 'pattern' in old ? old.pattern : 'address' in old ? old.address : '/'
    draft.value.trigger =
      type === 'on_interval' ? { type, seconds: 10 }
      : type === 'on_threshold' ? { type, address: where, above: 0 }
      : { type, pattern: where }
  },
})

function setActionType(i: number, type: RuleAction['type']) {
  const old = draft.value.actions[i]
  const address = 'address' in old ? old.address : '/'
  draft.value.actions[i] =
    type === 'delay' ? { type, milliseconds: 500 }
    : type === 'set' ? { type, address, value: 1 }
    : type === 'publish' ? { type, address }
    : { type, address, transform: { type: 'identity' } }
}

function parseValue(t: string): unknown {
  try {
    return JSON.parse(t)
  } catch {
    return t
  }
}

const preview = computed(() => {
  try {
    return sentence(asJson.value ? JSON.parse(text.value) : draft.value)
  } catch {
    return ''
  }
})

function save() {
  if (asJson.value) {
    try {
      emit('save', JSON.parse(text.value))
    } catch (e) {
      jsonError.value = (e as Error).message
    }
    return
  }
  const r = copy(draft.value)
  if (!r.conditions?.length) delete r.conditions
  if (!r.cooldown) delete r.cooldown
  if (!r.name) delete r.name
  emit('save', r)
}
</script>

<template>
  <form class="card stack" style="gap: 12px; box-shadow: 4px 4px 0 var(--sh)" @submit.prevent="save">
    <div class="row" style="justify-content: space-between">
      <span class="lbl">{{ isNew ? 'New rule' : `Edit ${rule.id}` }}</span>
      <label class="row m" style="gap: 6px; font-size: 12px"><input :checked="asJson" type="checkbox" @change.prevent="toggleJson(); ($event.target as HTMLInputElement).checked = asJson" /> Edit as JSON</label>
    </div>

    <template v-if="asJson">
      <textarea v-model="text" class="in m" rows="16" spellcheck="false" style="font-size: 12px" aria-label="Rule as JSON" />
      <p v-if="jsonError" class="error" style="margin: 0">{{ jsonError }}</p>
      <span class="dim" style="font-size: 12px">The format of the rules file: see docs/reference/rules-schema.md.</span>
    </template>

    <template v-else>
      <div class="row" style="gap: 10px">
        <label class="field" style="flex: 1 1 160px">
          <span class="lbl">Id</span>
          <input v-model="draft.id" class="in m" required :readonly="!isNew" pattern="[A-Za-z0-9_.\-]+" title="Letters, digits, dot, dash and underscore" />
        </label>
        <label class="field" style="flex: 2 1 220px">
          <span class="lbl">Name (optional)</span>
          <input v-model="draft.name" class="in" />
        </label>
      </div>

      <fieldset class="stack box">
        <legend class="lbl">When</legend>
        <select v-model="triggerType" class="in" aria-label="Trigger">
          <option value="on_change">a value changes</option>
          <option value="on_event">an event is published</option>
          <option value="on_threshold">a value crosses a line</option>
          <option value="on_interval">every few seconds</option>
        </select>
        <input v-if="'pattern' in draft.trigger" v-model="draft.trigger.pattern" class="in m" placeholder="/osc/fader/*" aria-label="Pattern" spellcheck="false" />
        <template v-if="draft.trigger.type === 'on_threshold'">
          <input v-model="draft.trigger.address" class="in m" placeholder="/sensors/temperature" aria-label="Address" spellcheck="false" />
          <div class="row" style="gap: 8px">
            <label class="field"><span class="lbl">Over</span><input :value="draft.trigger.above ?? ''" type="number" step="any" class="in" placeholder="none" @input="setLine('above', $event)" /></label>
            <label class="field"><span class="lbl">Under</span><input :value="draft.trigger.below ?? ''" type="number" step="any" class="in" placeholder="none" @input="setLine('below', $event)" /></label>
          </div>
        </template>
        <label v-if="draft.trigger.type === 'on_interval'" class="field"><span class="lbl">Seconds</span><input v-model.number="draft.trigger.seconds" type="number" min="1" class="in" /></label>
      </fieldset>

      <fieldset class="stack box">
        <legend class="lbl">Only if (optional)</legend>
        <div v-for="(c, i) in draft.conditions ?? []" :key="i" class="row" style="gap: 6px; flex-wrap: nowrap">
          <input v-model="c.address" class="in m" style="flex: 2; min-width: 0" placeholder="/system/mode" aria-label="Condition address" />
          <select v-model="c.op" class="in" style="width: auto" aria-label="Comparison">
            <option v-for="(words, op) in opNames" :key="op" :value="op">{{ words }}</option>
          </select>
          <input :value="JSON.stringify(c.value)" class="in m" style="flex: 1; min-width: 0" aria-label="Condition value" @change="c.value = parseValue(($event.target as HTMLInputElement).value) as never" />
          <button type="button" class="btn sm" aria-label="Remove condition" @click="draft.conditions!.splice(i, 1)">x</button>
        </div>
        <button type="button" class="btn sm" style="align-self: flex-start" @click="(draft.conditions ??= []).push({ address: '/', op: 'eq', value: 1 })">Add a condition</button>
      </fieldset>

      <fieldset class="stack box">
        <legend class="lbl">Then</legend>
        <div v-for="(a, i) in draft.actions" :key="i" class="stack" style="gap: 6px; padding-bottom: 8px; border-bottom: 1px solid var(--hair)">
          <div class="row" style="gap: 6px; flex-wrap: nowrap">
            <select :value="a.type" class="in" style="width: auto" aria-label="Action" @change="setActionType(i, ($event.target as HTMLSelectElement).value as RuleAction['type'])">
              <option value="set">set a value</option>
              <option value="set_from_trigger">pass the value on</option>
              <option value="publish">publish an event</option>
              <option value="delay">wait</option>
            </select>
            <input v-if="'address' in a" v-model="a.address" class="in m" style="flex: 1; min-width: 0" placeholder="/lights/master" aria-label="Action address" spellcheck="false" />
            <input v-if="a.type === 'delay'" v-model.number="a.milliseconds" type="number" min="0" class="in" style="width: 120px" aria-label="Milliseconds" />
            <button v-if="draft.actions.length > 1" type="button" class="btn sm" aria-label="Remove action" @click="draft.actions.splice(i, 1)">x</button>
          </div>
          <input v-if="a.type === 'set' || a.type === 'publish'" :value="a.value === undefined ? '' : JSON.stringify(a.value)" class="in m" placeholder="value as JSON" aria-label="Action value" @change="a.value = parseValue(($event.target as HTMLInputElement).value) as never" />
          <div v-if="a.type === 'set_from_trigger'" class="row" style="gap: 6px">
            <select :value="a.transform?.type ?? 'identity'" class="in" style="width: auto" aria-label="Shape" @change="a.transform = { identity: { type: 'identity' }, scale: { type: 'scale', factor: 1, offset: 0 }, clamp: { type: 'clamp', min: 0, max: 1 }, threshold: { type: 'threshold', value: 0.5 }, invert: { type: 'invert', min: 0, max: 1 } }[($event.target as HTMLSelectElement).value] as never">
              <option value="identity">as it is</option>
              <option value="scale">scaled</option>
              <option value="clamp">kept in a range</option>
              <option value="threshold">on or off at a line</option>
              <option value="invert">upside down</option>
            </select>
            <template v-if="a.transform?.type === 'scale'"><input v-model.number="a.transform.factor" type="number" step="any" class="in" style="width: 100px" aria-label="Factor" /><span class="dim">plus</span><input v-model.number="a.transform.offset" type="number" step="any" class="in" style="width: 100px" aria-label="Offset" /></template>
            <template v-if="a.transform?.type === 'clamp' || a.transform?.type === 'invert'"><input v-model.number="a.transform.min" type="number" step="any" class="in" style="width: 100px" aria-label="Lowest" /><span class="dim">to</span><input v-model.number="a.transform.max" type="number" step="any" class="in" style="width: 100px" aria-label="Highest" /></template>
            <input v-if="a.transform?.type === 'threshold'" v-model.number="a.transform.value" type="number" step="any" class="in" style="width: 100px" aria-label="Line" />
          </div>
        </div>
        <button type="button" class="btn sm" style="align-self: flex-start" @click="draft.actions.push({ type: 'set', address: '/', value: 1 })">Add an action</button>
      </fieldset>

      <label class="field" style="max-width: 220px">
        <span class="lbl">At most once every (seconds, optional)</span>
        <input :value="draft.cooldown ?? ''" type="number" min="0" step="any" class="in" @input="draft.cooldown = num($event)" />
      </label>
    </template>

    <p v-if="preview" class="dim" style="margin: 0; font-size: 13px">{{ preview }}</p>
    <div class="row" style="gap: 8px">
      <button class="btn p" type="submit">{{ isNew ? 'Add the rule' : 'Save' }}</button>
      <button class="btn" type="button" @click="emit('cancel')">Cancel</button>
    </div>
  </form>
</template>

<style scoped>
.box { border: 1.5px solid var(--hair); padding: 10px; gap: 8px; margin: 0; }
.box legend { padding: 0 4px; }
</style>
