<script setup lang="ts">
import type { Connection } from '../../lib/types'
import CollapsibleSection from '../shared/CollapsibleSection.vue'

const props = defineProps<{ modelValue: Connection }>()
const emit = defineEmits<{ 'update:modelValue': [value: Connection] }>()

function update(field: string, value: any) {
  emit('update:modelValue', { ...props.modelValue, [field]: value })
}
</script>

<template>
  <div class="protocol-form">
    <div class="form-group">
      <label class="form-label">Server</label>
      <input
        class="input"
        type="text"
        placeholder="localhost"
        :value="modelValue.host ?? 'localhost'"
        @input="update('host', ($event.target as HTMLInputElement).value)"
      />
    </div>
    <div class="form-group">
      <label class="form-label">Port</label>
      <input
        class="input"
        type="number"
        placeholder="3000"
        :value="modelValue.port ?? 3000"
        @input="update('port', Number(($event.target as HTMLInputElement).value))"
      />
    </div>
    <div class="form-group">
      <label class="form-label">Address prefix</label>
      <input
        class="input"
        type="text"
        placeholder="/"
        :value="modelValue.namespace ?? '/'"
        @input="update('namespace', ($event.target as HTMLInputElement).value)"
      />
    </div>

    <CollapsibleSection title="More settings">
      <div class="form-group">
        <label class="form-label">Token</label>
        <input
          class="input"
          type="password"
          placeholder="Bearer token"
          :value="modelValue.token ?? ''"
          @input="update('token', ($event.target as HTMLInputElement).value)"
        />
      </div>
    </CollapsibleSection>
  </div>
</template>
