<script setup lang="ts">
import { computed } from 'vue'
import type { LogEntry as LogEntryType } from '../../lib/types'
import { highlightSegments } from '../../lib/highlight'

const props = defineProps<{
  entry: LogEntryType
  highlight?: string
}>()

function formatTime(ts: number | string): string {
  const d = new Date(ts)
  return d.toLocaleTimeString('en-US', { hour12: false, hour: '2-digit', minute: '2-digit', second: '2-digit' })
}

// Log text is shown as text: it can carry markup from network peers.
const segments = computed(() => highlightSegments(props.entry.message, props.highlight))
</script>

<template>
  <div class="log-entry" :class="[`log-entry-${entry.level || 'info'}`]">
    <span class="log-timestamp">{{ formatTime(entry.timestamp) }}</span>
    <span class="log-level" :class="`log-level-${entry.level || 'info'}`">
      {{ (entry.level || 'info').toUpperCase() }}
    </span>
    <span v-if="entry.source" class="log-source">{{ entry.source }}</span>
    <span class="log-message"><template v-for="(seg, i) in segments" :key="i"><mark v-if="seg.mark">{{ seg.text }}</mark><template v-else>{{ seg.text }}</template></template></span>
  </div>
</template>
