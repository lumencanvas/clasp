<script setup lang="ts">
import { computed, ref } from 'vue'
import { useMonitor } from '../../composables/useMonitor'
import SignalRow from '../cards/SignalRow.vue'

const { signals, signalRate, clear } = useMonitor()

const filterText = ref('')
const filterProtocol = ref('')

const filteredSignals = computed(() => {
  let list = signals.value
  if (filterProtocol.value) {
    list = list.filter(s => s.protocol === filterProtocol.value)
  }
  if (filterText.value) {
    const q = filterText.value.toLowerCase()
    list = list.filter(s => (s.address || s.topic || '').toLowerCase().includes(q))
  }
  return list
})

const hasSignals = computed(() => filteredSignals.value.length > 0)
</script>

<template>
  <div class="pp-tool-page">
    <div class="pp-tool">
      <h1>Monitor</h1>
      <p>Every message on the Studio, newest first.</p>
      <input v-model="filterText" class="pb-input" placeholder="Filter by address" spellcheck="false" aria-label="Filter by address" />
      <select v-model="filterProtocol" class="pb-select" aria-label="Protocol">
        <option value="">Every protocol</option>
        <option value="clasp">CLASP</option>
        <option value="osc">OSC</option>
        <option value="midi">MIDI</option>
        <option value="artnet">Art-Net</option>
        <option value="sacn">sACN</option>
        <option value="dmx">DMX</option>
        <option value="mqtt">MQTT</option>
        <option value="websocket">WebSocket</option>
        <option value="http">HTTP</option>
      </select>
      <span class="rate">{{ signalRate }} a second</span>
      <button class="pb-btn small" @click="clear">Clear</button>
    </div>
    <div class="pp-bed">
      <div class="signal-monitor">
        <template v-if="hasSignals">
          <SignalRow v-for="(signal, i) in filteredSignals" :key="i" :signal="signal" />
        </template>
        <div v-else class="signal-empty">Nothing yet. Messages show here as they cross the Studio.</div>
      </div>
    </div>
  </div>
</template>
