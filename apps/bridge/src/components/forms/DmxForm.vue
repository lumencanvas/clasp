<script setup lang="ts">
import { ref, onMounted } from 'vue'
import type { Connection } from '../../lib/types'
import { useDevices } from '../../composables/useDevices'
import CollapsibleSection from '../shared/CollapsibleSection.vue'

const props = defineProps<{ modelValue: Connection }>()
const emit = defineEmits<{ 'update:modelValue': [value: Connection] }>()

const { listSerialPorts } = useDevices()
const serialPorts = ref<Array<{ path: string; name: string }>>([])

function update(field: string, value: any) {
  emit('update:modelValue', { ...props.modelValue, [field]: value })
}

// A new connection starts on the ENTTEC Pro. A saved connection without an
// interface predates the choice and runs virtual, so it shows as virtual.
const interfaceShown = () =>
  props.modelValue.dmxInterface ?? (props.modelValue.id ? 'virtual' : 'enttec-pro')

onMounted(async () => {
  if (!props.modelValue.id && !props.modelValue.dmxInterface) {
    update('dmxInterface', 'enttec-pro')
  }
  try {
    const ports = await listSerialPorts()
    if (ports) {
      serialPorts.value = ports
    }
  } catch {
    // Serial ports unavailable
  }
})
</script>

<template>
  <div class="protocol-form">
    <div class="form-group">
      <label class="form-label">Serial Port</label>
      <select
        class="select"
        :value="modelValue.serialPort ?? ''"
        @change="update('serialPort', ($event.target as HTMLSelectElement).value)"
      >
        <option value="">-- Select Port --</option>
        <option v-for="port in serialPorts" :key="port.path" :value="port.path">
          {{ port.name }} ({{ port.path }})
        </option>
      </select>
    </div>

    <div class="form-group">
      <label class="form-label">Interface</label>
      <select
        class="select"
        :value="interfaceShown()"
        @change="update('dmxInterface', ($event.target as HTMLSelectElement).value)"
      >
        <option value="enttec-pro">ENTTEC DMX USB Pro (or compatible)</option>
        <option value="open-dmx">ENTTEC Open DMX USB / FTDI cable</option>
        <option value="virtual">Virtual (no hardware)</option>
      </select>
    </div>

    <div class="form-group">
      <label class="form-label">Universe</label>
      <input
        class="input"
        type="number"
        min="0"
        placeholder="0"
        :value="modelValue.universe ?? 0"
        @input="update('universe', Number(($event.target as HTMLInputElement).value))"
      />
    </div>

    <CollapsibleSection title="ADVANCED">
      <div class="form-group">
        <label class="form-label">Namespace</label>
        <input
          class="input"
          type="text"
          placeholder="dmx"
          :value="modelValue.namespace ?? ''"
          @input="update('namespace', ($event.target as HTMLInputElement).value)"
        />
      </div>
      <div class="form-group">
        <label class="form-label">Direction</label>
        <select
          class="select"
          :value="modelValue.direction ?? 'output'"
          @change="update('direction', ($event.target as HTMLSelectElement).value)"
        >
          <option value="input">Input</option>
          <option value="output">Output</option>
          <option value="both">Both</option>
        </select>
      </div>
      <div class="form-group">
        <label class="form-label">Channels</label>
        <input
          class="input"
          type="number"
          min="1"
          max="512"
          placeholder="512"
          :value="modelValue.channels ?? 512"
          @input="update('channels', Number(($event.target as HTMLInputElement).value))"
        />
      </div>
      <div class="form-group">
        <label class="form-label">Refresh Rate (Hz)</label>
        <input
          class="input"
          type="number"
          min="1"
          max="44"
          placeholder="40"
          :value="modelValue.refreshRate ?? 40"
          @input="update('refreshRate', Number(($event.target as HTMLInputElement).value))"
        />
      </div>
    </CollapsibleSection>
  </div>
</template>
