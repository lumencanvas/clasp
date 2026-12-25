<script setup lang="ts">
import { ref } from 'vue'
import { useConfigExport } from '../../composables/useConfigExport'

const dialogRef = ref<HTMLDialogElement | null>(null)
const activeTab = ref<'cli' | 'docker' | 'js' | 'rust'>('cli')
const copied = ref(false)

const { cliOutput, dockerOutput, clientJsExample, clientRustExample, refresh } = useConfigExport()

const tabs = [
  { id: 'cli' as const, label: 'Command line' },
  { id: 'docker' as const, label: 'Docker' },
  { id: 'js' as const, label: 'JS client' },
  { id: 'rust' as const, label: 'Rust client' },
]

function currentOutput(): string {
  switch (activeTab.value) {
    case 'cli': return cliOutput.value
    case 'docker': return dockerOutput.value
    case 'js': return clientJsExample.value
    case 'rust': return clientRustExample.value
  }
}

async function copyToClipboard() {
  try {
    await navigator.clipboard.writeText(currentOutput())
    copied.value = true
    setTimeout(() => { copied.value = false }, 1500)
  } catch { /* fallback: noop */ }
}

function open() {
  void refresh()
  dialogRef.value?.showModal()
}

function close() {
  dialogRef.value?.close()
}

defineExpose({ open, close })
</script>

<template>
  <dialog ref="dialogRef" class="modal pb-dialog" @click.self="close">
    <div class="modal-content modal-content--wide">
      <div class="modal-header">
        <span class="modal-title">Run it from a command line</span>
        <button class="modal-close" @click="close">&times;</button>
      </div>

      <div class="export-tabs">
        <button
          v-for="tab in tabs"
          :key="tab.id"
          class="export-tab"
          :class="{ active: activeTab === tab.id }"
          @click="activeTab = tab.id"
        >
          {{ tab.label }}
        </button>
      </div>

      <div class="export-hint">The same Studio and devices as this app runs, with placeholders where a code or password goes. <a href="https://docs.clasp.to/deployment/relay" target="_blank" class="docs-link">Command reference</a></div>
      <div class="export-output">
        <pre class="code-block">{{ currentOutput() }}</pre>
      </div>

      <div class="modal-actions">
        <button class="btn btn-secondary" @click="copyToClipboard" title="Copy to clipboard">{{ copied ? 'Copied' : 'Copy' }}</button>
        <button class="btn btn-primary" title="Close export dialog" @click="close">Done</button>
      </div>
    </div>
  </dialog>
</template>

<style scoped>
.modal-content--wide { width: min(760px, calc(100vw - 48px)); }
.export-tabs { display: flex; gap: var(--sp2); padding: var(--sp4) var(--sp5) 0; }
.export-tab { height: 32px; padding: 0 var(--sp3); border: 1.5px solid var(--rule); border-radius: var(--r-ctl); background: var(--leaf); color: var(--graphite); font: 700 13px/1 var(--font-body); cursor: pointer; }
.export-tab:hover { background: var(--leaf-shade); color: var(--ink); }
.export-tab.active { background: var(--verdigris-wash); border-color: var(--verdigris); color: var(--verdigris-deep); }
.export-hint { padding: var(--sp3) var(--sp5) 0; font: 500 13px/1.45 var(--font-body); color: var(--graphite); }
.docs-link { color: var(--verdigris); font-weight: 700; text-decoration: none; }
.docs-link:hover { text-decoration: underline; }
.export-output { max-height: 50vh; overflow-y: auto; padding: var(--sp3) var(--sp5) var(--sp5); }
.code-block { margin: 0; padding: var(--sp4); border-radius: var(--r-card); background: var(--code-bed); color: var(--code-ink); font: 500 12.5px/1.55 var(--font-code); white-space: pre-wrap; overflow-wrap: anywhere; }
</style>
