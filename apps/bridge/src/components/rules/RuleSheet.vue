<script setup lang="ts">
// Write or change one rule: when, only if, then do, at most how often.
// The fields are the relay's own (crates/clasp-rules/src/file.rs).
import { computed, ref } from 'vue'
import type { Rule, RuleAction, RuleShape, RuleTrigger } from '../../lib/types'
import { ruleWords } from '../../lib/rule-words'
import Sheet from '../patch/Sheet.vue'

const props = defineProps<{ rule: Rule | null }>()
const emit = defineEmits<{ save: [rule: Rule]; close: [] }>()

/** Older rules kept one threshold and a direction: shown as over and under. */
function trigger(t: RuleTrigger): RuleTrigger {
  const out = { ...t }
  if (out.type === 'on_threshold' && out.above === undefined && out.below === undefined && out.threshold !== undefined) {
    if (out.direction !== 'falling') out.above = out.threshold
    if (out.direction === 'falling' || out.direction === 'both') out.below = out.threshold
  }
  delete out.threshold
  delete out.direction
  return out
}

const r = props.rule
const draft = ref<Rule>(
  r
    ? { ...JSON.parse(JSON.stringify(r)), trigger: trigger(r.trigger) }
    : { id: `rule-${Date.now().toString(36)}`, name: '', enabled: true, trigger: { type: 'on_change', address: '' }, conditions: [], actions: [{ type: 'set', address: '', value: '' }] }
)
const cooldown = ref(r?.cooldown ? r.cooldown / 1000 : 0)

const words = computed(() => ruleWords(draft.value))
const missing = computed(() => {
  const t = draft.value.trigger
  if ((t.type === 'on_change' || t.type === 'on_threshold') && !t.address?.trim()) return 'Say which address to watch.'
  if (t.type === 'on_event' && !t.event?.trim()) return 'Say which event to wait for.'
  if (t.type === 'on_threshold' && t.above === undefined && t.below === undefined) return 'Give a level to go over or under.'
  if (draft.value.actions.some((a) => a.type !== 'delay' && !a.address.trim())) return 'Every action needs an address.'
  return ''
})

function num(v: string): number | undefined {
  return v.trim() === '' || !Number.isFinite(Number(v)) ? undefined : Number(v)
}

function setTriggerType(type: RuleTrigger['type']) {
  const keep = draft.value.trigger.address
  draft.value.trigger = type === 'on_interval' ? { type, seconds: 5 } : type === 'on_event' ? { type, event: '' } : { type, address: keep ?? '' }
}

function setActionType(a: RuleAction, type: RuleAction['type']) {
  a.type = type
  if (type === 'delay') a.delayMs = a.delayMs ?? 250
  if (type !== 'set_from_trigger') delete a.shape
}

function setShape(a: RuleAction, type: string) {
  if (!type) delete a.shape
  else a.shape = { type } as RuleShape
}

function save() {
  if (missing.value) return
  emit('save', {
    ...draft.value,
    name: draft.value.name.trim() || words.value.slice(0, 48),
    cooldown: cooldown.value > 0 ? Math.round(cooldown.value * 1000) : undefined,
  })
}
</script>

<template>
  <Sheet :title="rule ? 'Change the rule' : 'A new rule'" subtitle="When something happens, if it should, do something." wide @close="emit('close')">
    <form id="rule-form" class="form" @submit.prevent="save">
      <label class="pp-field">
        <span>Name</span>
        <input v-model="draft.name" class="pb-input" placeholder="Fan on when hot" />
      </label>

      <h3>When</h3>
      <div class="pp-grid">
        <label class="pp-field">
          <span>This happens</span>
          <select class="pb-select" :value="draft.trigger.type" @change="setTriggerType(($event.target as HTMLSelectElement).value as any)">
            <option value="on_change">a value changes</option>
            <option value="on_threshold">a value goes over or under a level</option>
            <option value="on_event">an event fires</option>
            <option value="on_interval">every few seconds</option>
          </select>
        </label>
        <label v-if="draft.trigger.type === 'on_change' || draft.trigger.type === 'on_threshold'" class="pp-field">
          <span>Address {{ draft.trigger.type === 'on_change' ? '(* and ** match parts)' : '' }}</span>
          <input v-model="draft.trigger.address" class="pb-input" placeholder="/sensors/temp" spellcheck="false" />
        </label>
        <label v-if="draft.trigger.type === 'on_event'" class="pp-field">
          <span>Event address (* and ** match parts)</span>
          <input v-model="draft.trigger.event" class="pb-input" placeholder="/cue/go" spellcheck="false" />
        </label>
        <label v-if="draft.trigger.type === 'on_interval'" class="pp-field">
          <span>Seconds</span>
          <input v-model.number="draft.trigger.seconds" class="pb-input" type="number" min="1" step="1" />
        </label>
      </div>
      <div v-if="draft.trigger.type === 'on_threshold'" class="pp-grid">
        <label class="pp-field">
          <span>Goes over</span>
          <input class="pb-input" type="number" step="any" :value="draft.trigger.above ?? ''" placeholder="none" @input="draft.trigger.above = num(($event.target as HTMLInputElement).value)" />
        </label>
        <label class="pp-field">
          <span>or goes under</span>
          <input class="pb-input" type="number" step="any" :value="draft.trigger.below ?? ''" placeholder="none" @input="draft.trigger.below = num(($event.target as HTMLInputElement).value)" />
        </label>
      </div>

      <h3>Only if <small>optional</small></h3>
      <div v-for="(c, i) in draft.conditions" :key="i" class="line">
        <input v-model="c.address" class="pb-input" placeholder="/system/mode" spellcheck="false" aria-label="Address" />
        <select v-model="c.operator" class="pb-select" aria-label="Comparison">
          <option value="eq">is</option>
          <option value="ne">is not</option>
          <option value="gt">is over</option>
          <option value="gte">is at least</option>
          <option value="lt">is under</option>
          <option value="lte">is at most</option>
        </select>
        <input v-model="c.value" class="pb-input" placeholder="auto" aria-label="Value" />
        <button type="button" class="pb-btn small quiet" @click="draft.conditions.splice(i, 1)">Remove</button>
      </div>
      <button type="button" class="pb-btn small" @click="draft.conditions.push({ address: '', operator: 'eq', value: '' })">Add a condition</button>

      <h3>Then</h3>
      <div v-for="(a, i) in draft.actions" :key="i" class="act">
        <div class="line">
          <select class="pb-select" :value="a.type" aria-label="Action" @change="setActionType(a, ($event.target as HTMLSelectElement).value as any)">
            <option value="set">set a value</option>
            <option value="set_from_trigger">pass the value on</option>
            <option value="publish">send an event</option>
            <option value="delay">wait</option>
          </select>
          <input v-if="a.type !== 'delay'" v-model="a.address" class="pb-input" placeholder="/fan" spellcheck="false" aria-label="Address" />
          <input v-if="a.type === 'set' || a.type === 'publish'" v-model="a.value" class="pb-input" :placeholder="a.type === 'set' ? '1' : 'value, optional'" aria-label="Value" />
          <label v-if="a.type === 'delay'" class="ms">
            <input v-model.number="a.delayMs" class="pb-input" type="number" min="0" aria-label="Milliseconds" /> ms, then the rest
          </label>
          <button v-if="draft.actions.length > 1" type="button" class="pb-btn small quiet" @click="draft.actions.splice(i, 1)">Remove</button>
        </div>
        <div v-if="a.type === 'set_from_trigger'" class="line shape">
          <select class="pb-select" :value="a.shape?.type ?? ''" aria-label="Shape" @change="setShape(a, ($event.target as HTMLSelectElement).value)">
            <option value="">as it is</option>
            <option value="scale">scaled</option>
            <option value="clamp">kept in a range</option>
            <option value="invert">flipped</option>
            <option value="threshold">as one of two values</option>
          </select>
          <template v-if="a.shape?.type === 'scale'">
            <label>times <input v-model.number="a.shape.factor" class="pb-input" type="number" step="any" placeholder="1" /></label>
            <label>plus <input v-model.number="a.shape.offset" class="pb-input" type="number" step="any" placeholder="0" /></label>
          </template>
          <template v-if="a.shape?.type === 'clamp' || a.shape?.type === 'invert'">
            <label>from <input v-model.number="a.shape.min" class="pb-input" type="number" step="any" placeholder="0" /></label>
            <label>to <input v-model.number="a.shape.max" class="pb-input" type="number" step="any" placeholder="1" /></label>
          </template>
          <template v-if="a.shape?.type === 'threshold'">
            <label>at <input v-model.number="a.shape.value" class="pb-input" type="number" step="any" placeholder="0.5" /></label>
            <label>over it <input v-model="a.shape.above" class="pb-input" placeholder="1" /></label>
            <label>under it <input v-model="a.shape.below" class="pb-input" placeholder="0" /></label>
          </template>
        </div>
      </div>
      <button type="button" class="pb-btn small" @click="draft.actions.push({ type: 'set', address: '', value: '' })">Add an action</button>

      <h3>At most</h3>
      <label class="line ms">
        once every <input v-model.number="cooldown" class="pb-input" type="number" min="0" step="any" aria-label="Seconds between runs" /> seconds (0: every time)
      </label>

      <p class="says" aria-live="polite">{{ missing || words }}</p>
    </form>

    <template #footer>
      <button type="button" class="pb-btn" @click="emit('close')">Cancel</button>
      <button type="submit" form="rule-form" class="pb-btn primary" :disabled="!!missing">{{ rule ? 'Save' : 'Add the rule' }}</button>
    </template>
  </Sheet>
</template>

<style scoped>
.form { display: flex; flex-direction: column; gap: var(--sp2); }
h3 { margin: var(--sp4) 0 0; font: 600 16px/1.2 var(--font-display); color: var(--ink); }
h3 small { font: 500 12px/1 var(--font-body); color: var(--pencil); margin-left: var(--sp2); }
.line { display: flex; flex-wrap: wrap; align-items: center; gap: var(--sp2); }
.line > .pb-input { flex: 1; min-width: 120px; }
.line > .pb-select { flex: 0 0 auto; width: auto; min-width: 170px; }
.act { display: flex; flex-direction: column; gap: var(--sp2); }
.shape { margin-left: var(--sp5); font: 600 13px/1 var(--font-body); color: var(--graphite); }
.shape label, .ms { display: inline-flex; align-items: center; gap: var(--sp2); font: 600 13px/1 var(--font-body); color: var(--graphite); }
.shape .pb-input, .ms .pb-input { flex: 0 0 96px; width: 96px; }
.pb-btn.small { align-self: flex-start; }
.says { margin: var(--sp4) 0 0; padding: var(--sp3); border-radius: var(--r-ctl); background: var(--verdigris-wash); border: 1.5px solid var(--verdigris-rule); font: 600 13px/1.45 var(--font-body); color: var(--ink); }
</style>
