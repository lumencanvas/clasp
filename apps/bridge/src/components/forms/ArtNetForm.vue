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
      <label class="form-label">Listen on</label>
      <input
        class="input"
        type="text"
        placeholder="0.0.0.0"
        :value="modelValue.host ?? '0.0.0.0'"
        @input="update('host', ($event.target as HTMLInputElement).value)"
      />
    </div>
    <div class="form-group">
      <label class="form-label">Port</label>
      <input
        class="input"
        type="number"
        placeholder="6454"
        min="0"
        :value="modelValue.port ?? 6454"
        @input="update('port', Number(($event.target as HTMLInputElement).value))"
      />
      <span class="form-hint">0 picks any free port: right for lights you only send to.</span>
    </div>
    <div class="form-group">
      <label class="form-label">Send to</label>
      <input
        class="input"
        type="text"
        placeholder="192.168.1.50:6454"
        :value="modelValue.outputAddress ?? ''"
        @input="update('outputAddress', ($event.target as HTMLInputElement).value)"
      />
      <div class="form-hint">The Art-Net node to light, or 255.255.255.255:6454 for every node on the network. Leave it empty to only receive.</div>
    </div>
    <div class="form-group">
      <label class="form-label">Subnet</label>
      <input
        class="input"
        type="number"
        min="0"
        max="15"
        placeholder="0"
        :value="modelValue.subnet ?? 0"
        @input="update('subnet', Number(($event.target as HTMLInputElement).value))"
      />
    </div>
    <div class="form-group">
      <label class="form-label">Universe</label>
      <input
        class="input"
        type="number"
        min="0"
        max="15"
        placeholder="0"
        :value="modelValue.universe ?? 0"
        @input="update('universe', Number(($event.target as HTMLInputElement).value))"
      />
    </div>

    <CollapsibleSection title="More settings">
      <div class="form-group">
        <label class="form-label">Address prefix</label>
        <input
          class="input"
          type="text"
          placeholder="artnet"
          :value="modelValue.namespace ?? ''"
          @input="update('namespace', ($event.target as HTMLInputElement).value)"
        />
      </div>
    </CollapsibleSection>
  </div>
</template>
