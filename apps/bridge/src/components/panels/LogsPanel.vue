<script setup lang="ts">
import { ref, nextTick, watch } from 'vue'
import { useLogs } from '../../composables/useLogs'
import LogEntry from '../cards/LogEntry.vue'

const {
  filteredLogs,
  logCounts,
  systemLogs,
  clear,
  exportLogs,
  setLevelFilter,
  setSearchQuery,
  searchQuery,
  levelFilter,
} = useLogs()

const logViewerRef = ref<HTMLDivElement | null>(null)

function onFilterText(e: Event) {
  setSearchQuery((e.target as HTMLInputElement).value)
}

function onFilterLevel(e: Event) {
  setLevelFilter((e.target as HTMLSelectElement).value)
}

watch(filteredLogs, () => {
  nextTick(() => {
    const el = logViewerRef.value
    if (el) el.scrollTop = el.scrollHeight
  })
})
</script>

<template>
  <div class="pp-tool-page">
    <div class="pp-tool">
      <h1>Logs</h1>
      <p>What the Studio and the app said.</p>
      <input :value="searchQuery" class="pb-input" placeholder="Search" spellcheck="false" aria-label="Search the logs" @input="onFilterText" />
      <select :value="levelFilter" class="pb-select" aria-label="Level" @change="onFilterLevel">
        <option value="all">Everything</option>
        <option value="error">Errors</option>
        <option value="warning">Warnings and errors</option>
        <option value="info">Info and up</option>
        <option value="debug">Debug and up</option>
      </select>
      <button class="pb-btn small" @click="exportLogs">Save</button>
      <button class="pb-btn small quiet" @click="clear">Clear</button>
    </div>
    <div class="pp-counts">
      <span class="bad">{{ logCounts.error || 0 }} errors</span>
      <span class="warn">{{ logCounts.warning || 0 }} warnings</span>
      <span>{{ logCounts.info || 0 }} info</span>
      <span v-if="searchQuery">{{ filteredLogs.length }} match</span>
    </div>
    <div ref="logViewerRef" class="pp-bed">
      <div class="log-viewer">
        <template v-if="filteredLogs.length > 0">
          <LogEntry v-for="(entry, i) in filteredLogs" :key="i" :entry="entry" :highlight="searchQuery" />
        </template>
        <div v-else class="log-empty">{{ systemLogs.length === 0 && !filteredLogs.length ? 'Nothing logged yet.' : 'Nothing matches.' }}</div>
      </div>
    </div>
  </div>
</template>
