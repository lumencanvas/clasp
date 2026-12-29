<script setup lang="ts">
// A button that asks once, in place, before doing something that cannot be
// taken back. No browser dialogs.
import { ref } from 'vue'

const props = defineProps<{ label: string; confirm: string; cancel?: string; danger?: boolean; small?: boolean; disabled?: boolean }>()
const emit = defineEmits<{ yes: [] }>()
const asking = ref(false)
void props
</script>

<template>
  <span class="row" style="gap: 6px; display: inline-flex">
    <button v-if="!asking" class="btn" :class="{ danger, sm: small }" :disabled="disabled" @click="asking = true">{{ label }}</button>
    <template v-else>
      <button class="btn p" :class="{ danger, sm: small }" @click="asking = false; emit('yes')">{{ confirm }}</button>
      <button class="btn" :class="{ sm: small }" @click="asking = false">{{ cancel ?? 'Keep' }}</button>
    </template>
  </span>
</template>
