<script setup lang="ts">
import { ref, onMounted } from 'vue'
import type { Connection } from '../../lib/types'
import { useDevices } from '../../composables/useDevices'
import CollapsibleSection from '../shared/CollapsibleSection.vue'

const props = defineProps<{ modelValue: Connection }>()
const emit = defineEmits<{ 'update:modelValue': [value: Connection] }>()

const { listMidiPorts } = useDevices()
const midiInputs = ref<Array<{ id: string; name: string }>>([])
const midiOutputs = ref<Array<{ id: string; name: string }>>([])
const looked = ref(false)

function update(field: string, value: any) {
  emit('update:modelValue', { ...props.modelValue, [field]: value })
}

async function look() {
  try {
    const ports = await listMidiPorts()
    midiInputs.value = ports?.inputs ?? []
    midiOutputs.value = ports?.outputs ?? []
  } catch {
    // MIDI ports unavailable
  }
  looked.value = true
}

onMounted(look)
</script>

<template>
  <div class="protocol-form">
    <div v-if="looked && !midiInputs.length && !midiOutputs.length" class="form-hint none">
      No MIDI device found. Plug it in, then
      <button type="button" class="pb-btn small" @click="look">Look again</button>
    </div>
    <div class="form-group">
      <label class="form-label">Input port</label>
      <select
        class="select"
        :value="modelValue.inputPort ?? ''"
        @change="update('inputPort', ($event.target as HTMLSelectElement).value)"
      >
        <option value="">First input found</option>
        <option v-for="port in midiInputs" :key="port.id" :value="port.id">
          {{ port.name }}
        </option>
      </select>
    </div>
    <div class="form-group">
      <label class="form-label">Output port</label>
      <select
        class="select"
        :value="modelValue.outputPort ?? ''"
        @change="update('outputPort', ($event.target as HTMLSelectElement).value)"
      >
        <option value="">None (receive only)</option>
        <option v-for="port in midiOutputs" :key="port.id" :value="port.id">
          {{ port.name }}
        </option>
      </select>
    </div>

    <CollapsibleSection title="More settings">
      <div class="form-group">
        <label class="form-label">Address prefix</label>
        <input
          class="input"
          type="text"
          placeholder="midi"
          :value="modelValue.namespace ?? ''"
          @input="update('namespace', ($event.target as HTMLInputElement).value)"
        />
      </div>
    </CollapsibleSection>
  </div>
</template>

<style scoped>
.none {
  display: flex; align-items: center; gap: var(--sp2, 8px); flex-wrap: wrap;
  margin-bottom: var(--sp3, 12px);
}
</style>
