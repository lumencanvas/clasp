<script setup lang="ts">
// One write check: its kind, in words, and the fields that kind needs.
import { computed } from 'vue'
import { CHECKS, FIELD_LABELS, type Check, type CheckType } from '../../lib/access-config'

const check = defineModel<Check>({ required: true })
const emit = defineEmits<{ remove: [] }>()

const kind = computed(() => CHECKS.find((k) => k.type === check.value.type) ?? CHECKS[0])
const text = computed(() => kind.value.fields.filter((f) => f !== 'allow_if_missing' && f !== 'allow_null'))
const flags = computed(() => kind.value.fields.filter((f) => f === 'allow_if_missing' || f === 'allow_null'))

function setType(type: CheckType) {
  // Keep fields the new kind also has.
  const keep = CHECKS.find((k) => k.type === type)!.fields
  const next: Check = { type }
  for (const f of keep) if (check.value[f] !== undefined) (next as any)[f] = check.value[f]
  check.value = next
}

function set(field: keyof Check, value: string | boolean) {
  const next = { ...check.value } as any
  if (value === '' || value === false) delete next[field]
  else next[field] = value
  check.value = next
}
</script>

<template>
  <div class="check">
    <select class="pb-select" :value="check.type" aria-label="Kind of check" @change="setType(($event.target as HTMLSelectElement).value as CheckType)">
      <option v-for="k in CHECKS" :key="k.type" :value="k.type">{{ k.say }}</option>
    </select>
    <label v-for="f in text" :key="f" class="pp-field">
      <span>{{ FIELD_LABELS[f] }}</span>
      <input class="pb-input" :value="check[f] ?? ''" spellcheck="false" @input="set(f, ($event.target as HTMLInputElement).value)" />
    </label>
    <label v-for="f in flags" :key="f" class="pp-check">
      <input type="checkbox" :checked="!!check[f]" @change="set(f, ($event.target as HTMLInputElement).checked)" />
      {{ FIELD_LABELS[f] }}
    </label>
    <button type="button" class="pb-btn small quiet" aria-label="Remove this check" @click="emit('remove')">Remove</button>
  </div>
</template>

<style scoped>
.check { display: grid; grid-template-columns: minmax(220px, 1fr) repeat(auto-fit, minmax(180px, 1fr)); gap: var(--sp2) var(--sp3); align-items: end; padding: var(--sp2) 0; border-top: 1.5px dashed var(--seam); }
.check:first-of-type { border-top: 0; }
.check .pb-btn { justify-self: end; }
</style>
