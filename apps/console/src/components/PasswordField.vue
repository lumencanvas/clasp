<script setup lang="ts">
// A new-password input that says how long it must be as you type.
import { computed } from 'vue'
import { app } from '../lib/session'

const props = defineProps<{ label: string; autocomplete?: string }>()
const model = defineModel<string>({ required: true })
const min = computed(() => app.state?.password_min ?? 15)
const left = computed(() => Math.max(0, min.value - [...model.value].length))
const id = `pw-${Math.random().toString(36).slice(2)}`
void props
</script>

<template>
  <label class="field" :for="id">
    <span class="lbl">{{ label }}</span>
    <input :id="id" v-model="model" class="in" type="password" :autocomplete="autocomplete ?? 'new-password'" required />
    <span class="m" style="font-size: 12px" :style="{ color: left ? 'var(--dim)' : 'var(--ok)' }">
      {{ left ? `${left} more characters. A few unrelated words works well.` : 'Long enough.' }}
    </span>
  </label>
</template>
