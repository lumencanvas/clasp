<script setup lang="ts">
import type { Signal } from '../../lib/types'
import { readout } from '../../lib/readout'

const props = defineProps<{ signal: Signal }>()

function protocolClass(protocol?: string): string {
  return `protocol-${protocol || 'unknown'}`
}

// The patchbay's readout, so a value reads the same in both; text keeps more.
function formatValue(val: any): string {
  if (typeof val === 'string') return val.length > 24 ? val.slice(0, 24) + '...' : val
  return readout(val)
}

function barWidth(val: any): string {
  const n = typeof val === 'number' ? val : parseFloat(val)
  if (isNaN(n)) return '0%'
  return `${Math.min(Math.max(n * 100, 0), 100)}%`
}
</script>

<template>
  <div class="signal-item" :class="{ 'signal-forwarded': signal.forwarded }">
    <span class="signal-direction">{{ signal.forwarded ? '->' : '<-' }}</span>
    <span class="signal-protocol-badge" :class="protocolClass(signal.protocol)">
      {{ (signal.protocol || '?').toUpperCase() }}
    </span>
    <span class="signal-address">{{ signal.address || signal.topic || '?' }}</span>
    <span class="signal-value">{{ formatValue(signal.value) }}</span>
    <div class="signal-bar">
      <div class="signal-bar-fill" :style="{ width: barWidth(signal.value) }"></div>
    </div>
  </div>
</template>
