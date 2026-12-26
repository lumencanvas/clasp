<script setup lang="ts">
// A small stepped line of recent values, hard edged like the rest.
import { computed } from 'vue'

const props = defineProps<{ values: number[]; color?: string; label: string }>()
const W = 240
const H = 44
const path = computed(() => {
  const v = props.values
  if (v.length < 2) return ''
  const max = Math.max(1, ...v)
  const step = W / (v.length - 1)
  return v.map((n, i) => `${i ? 'L' : 'M'}${(i * step).toFixed(1)},${(H - 2 - (n / max) * (H - 6)).toFixed(1)}`).join(' ')
})
</script>

<template>
  <svg :viewBox="`0 0 ${W} ${H}`" preserveAspectRatio="none" role="img" :aria-label="label" style="width: 100%; height: 44px; display: block">
    <line x1="0" :y1="H - 1" :x2="W" :y2="H - 1" stroke="var(--hair)" stroke-width="1.5" />
    <path :d="path" fill="none" :stroke="color ?? 'var(--teal)'" stroke-width="2" vector-effect="non-scaling-stroke" />
  </svg>
</template>
