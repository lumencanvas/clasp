<script setup lang="ts">
import { computed } from 'vue'
import type { SignalRoute } from '../../lib/types'
import { useRoutes } from '../../composables/useRoutes'
import { formatTransformBadge } from '../../lib/transforms'

const props = defineProps<{ route: SignalRoute }>()
const emit = defineEmits<{ edit: [route: SignalRoute] }>()
const { remove } = useRoutes()

// Computed: a route changed in the sheet keeps this row.
const transformLabel = computed(() => formatTransformBadge(props.route.transform))
</script>

<template>
  <div class="pp-row route">
    <div class="end">
      <small>{{ route.source?.protocol || 'any' }}</small>
      <code>{{ route.source?.address || '*' }}</code>
    </div>
    <span class="via">{{ transformLabel }}</span>
    <div class="end">
      <small>{{ route.target?.protocol || 'any' }}</small>
      <code>{{ route.target?.address || '*' }}</code>
    </div>
    <div class="acts">
      <button class="pb-btn small" @click="emit('edit', route)">Change</button>
      <button class="pb-btn small quiet" @click="remove(route.id)">Remove</button>
    </div>
  </div>
</template>

<style scoped>
.route { display: grid; grid-template-columns: minmax(0, 1fr) auto minmax(0, 1fr) auto; align-items: center; gap: var(--sp3); }
.end { min-width: 0; display: flex; flex-direction: column; gap: 2px; }
.end small { font: 600 11px/1 var(--font-body); color: var(--pencil); text-transform: uppercase; letter-spacing: .04em; }
.end code { font: 600 13px/1.3 var(--font-code); color: var(--ink); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.via { padding: 3px 10px; border: 1.5px solid var(--verdigris-rule); border-radius: 999px; background: var(--verdigris-wash); color: var(--verdigris-deep); font: 600 12px/1.3 var(--font-body); white-space: nowrap; }
.acts { display: flex; gap: var(--sp2); }
</style>
