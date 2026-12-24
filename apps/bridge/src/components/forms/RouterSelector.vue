<script setup lang="ts">
import { useRouters } from '../../composables/useRouters'

defineProps<{ modelValue: string }>()
const emit = defineEmits<{ 'update:modelValue': [value: string] }>()

const { routers } = useRouters()
</script>

<template>
  <div class="form-group">
    <label class="form-label">Router</label>
    <select
      class="select"
      :value="modelValue"
      required
      @change="emit('update:modelValue', ($event.target as HTMLSelectElement).value)"
    >
      <option value="" disabled>Choose a router</option>
      <option
        v-for="router in routers"
        :key="router.id"
        :value="router.id"
      >
        {{ router.name }} ({{ router.status }})
      </option>
    </select>
  </div>
</template>
