<script setup lang="ts">
import { computed, nextTick, ref, watch } from 'vue'
import { useRoute } from 'vue-router'
import { api, type HostInfo } from '../lib/api'
import { usePoll } from '../lib/poll'
import { app } from '../lib/session'

const { data, error } = usePoll(() => api.get<HostInfo>('/host'), 15000)
const onlyChanged = ref(false)
const copied = ref(false)
// Opened on one setting (from search): bring it into view and mark it.
const focus = typeof useRoute().query.flag === 'string' ? (useRoute().query.flag as string) : ''
watch(data, async (d) => {
  if (!focus || !d) return
  await nextTick()
  document.getElementById(`setting-${focus}`)?.scrollIntoView({ block: 'center' })
}, { once: true })

const sections = computed(() => {
  const groups = new Map<string, HostInfo['settings']>()
  for (const s of data.value?.settings ?? []) {
    if (onlyChanged.value && !s.changed) continue
    groups.set(s.section, [...(groups.get(s.section) ?? []), s])
  }
  return [...groups]
})

const features = computed(() => (data.value?.features ?? []).filter((f) => app.advanced || f.compiled))

async function copy() {
  if (!data.value?.command_line) return
  await navigator.clipboard.writeText(data.value.command_line)
  copied.value = true
  window.setTimeout(() => (copied.value = false), 1500)
}
</script>

<template>
  <div class="page">
    <div class="page-head">
      <div class="intro">
        <h1 class="h" style="font-size: 34px">Settings</h1>
        <span>How this server is running: its ways in, what it was built with, and every setting in effect. Secrets are never shown.</span>
      </div>
    </div>

    <p v-if="error" class="banner bad" role="alert">{{ error }}</p>

    <template v-if="data">
      <div v-for="note in data.notes" :key="note.title" class="banner" :class="note.level === 'warn' ? 'warn' : 'info'">
        <div class="stack" style="gap: 2px">
          <span style="font-weight: 700">{{ note.title }}</span>
          <span class="dim">{{ note.detail }}</span>
        </div>
      </div>

      <div class="card scroll" style="padding: 0">
        <div style="padding: 14px 18px 4px"><span class="lbl">Ways in</span></div>
        <table class="t">
          <thead><tr><th scope="col">Listener</th><th scope="col">Address</th><th scope="col">Clients need</th></tr></thead>
          <tbody>
            <tr v-for="l in data.listeners" :key="l.name + l.address">
              <td style="font-weight: 700">{{ l.name }}</td>
              <td class="m">{{ l.protocol }} {{ l.address }}</td>
              <td>{{ l.protected_by }}</td>
            </tr>
          </tbody>
        </table>
        <div v-if="!data.listeners.length" class="empty">This program did not list its listeners.</div>
      </div>

      <div v-if="features.length" class="card stack">
        <span class="lbl">Features</span>
        <div class="grid" style="gap: 10px">
          <div v-for="f in features" :key="f.name" class="stack" style="gap: 4px; border: 1.5px solid var(--hair); padding: 12px" :style="{ background: f.enabled ? 'var(--tealbg)' : 'var(--card)' }">
            <div class="row" style="justify-content: space-between">
              <span style="font-weight: 700">{{ f.name }}</span>
              <span class="pill" :class="f.enabled ? 'ok' : f.compiled ? 'teal' : 'warn'">{{ f.enabled ? 'On' : f.compiled ? 'Off' : 'Not built in' }}</span>
            </div>
            <span class="dim" style="font-size: 13px">{{ f.description }}</span>
            <span v-if="f.flag && !f.enabled && f.compiled" class="m" style="font-size: 12px">Turn on with <code>{{ f.flag }}</code></span>
          </div>
        </div>
      </div>

      <div class="card stack" style="gap: 12px">
        <div class="row" style="justify-content: space-between">
          <span class="lbl">Settings in effect</span>
          <label class="row m" style="gap: 6px; font-size: 12px"><input v-model="onlyChanged" type="checkbox" /> Only what differs from the defaults</label>
        </div>
        <div v-for="[section, items] in sections" :key="section" class="stack" style="gap: 0">
          <span class="lbl" style="padding: 8px 0; border-bottom: 1.5px solid var(--line)">{{ section }}</span>
          <div v-for="s in items" :id="`setting-${s.flag}`" :key="s.flag" class="row" :class="{ focus: s.flag === focus }" style="justify-content: space-between; padding: 8px 0; border-bottom: 1px solid var(--hair); gap: 16px">
            <div class="stack" style="gap: 0; flex: 1 1 260px">
              <span>{{ s.label }}</span>
              <span v-if="app.advanced" class="m dim" style="font-size: 11px">{{ s.flag }}</span>
            </div>
            <span class="m" :style="{ fontWeight: s.changed ? 700 : 400, color: s.changed ? 'var(--ink)' : 'var(--dim)' }" style="font-size: 13px; word-break: break-all">{{ s.value }}</span>
          </div>
        </div>
        <div v-if="!sections.length" class="empty">{{ onlyChanged ? 'Everything is at its default.' : 'This program did not list its settings.' }}</div>
      </div>

      <div v-if="data.command_line" class="card stack" style="gap: 10px">
        <div class="row" style="justify-content: space-between">
          <span class="lbl">The command line for this setup</span>
          <button class="btn sm" @click="copy">{{ copied ? 'Copied' : 'Copy' }}</button>
        </div>
        <pre class="code" style="margin: 0; padding: 12px; white-space: pre-wrap">{{ data.command_line }}</pre>
        <span class="dim" style="font-size: 13px">Settings change through the command line or the config file, so they stay in version control. Secrets appear as placeholders.</span>
      </div>
    </template>
  </div>
</template>

<style scoped>
.focus { background: var(--tealbg); outline: 1.5px solid var(--teal); }
</style>
