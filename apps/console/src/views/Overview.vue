<script setup lang="ts">
import { computed } from 'vue'
import Icon from '../components/Icon.vue'
import Spark from '../components/Spark.vue'
import { api, type Overview } from '../lib/api'
import { count } from '../lib/format'
import { usePoll } from '../lib/poll'
import { app } from '../lib/session'

const { data, error } = usePoll(() => api.get<Overview>('/overview'), 2000)

const room = computed(() => {
  const o = data.value
  if (!o || !o.max_sessions) return 0
  return Math.min(100, Math.round((o.sessions / o.max_sessions) * 100))
})

const health = computed(() => {
  const o = data.value
  if (!o) return null
  const warnings = o.notes.filter((n) => n.level === 'warn')
  if (room.value >= 90) return { kind: 'bad', title: 'Nearly full.', detail: `${count(o.sessions)} of ${count(o.max_sessions)} client slots are taken. New clients will be refused soon.` }
  if (warnings.length) return { kind: 'warn', title: `${warnings.length} thing${warnings.length > 1 ? 's' : ''} to look at.`, detail: warnings.map((w) => w.title).join('. ') + '.' }
  return { kind: 'ok', title: 'Running normally.', detail: `${count(o.sessions)} clients connected, ${count(o.params)} values held.` }
})

const security = computed(() => {
  switch (data.value?.security) {
    case 'open': return { label: 'Open: no sign-in needed', cls: 'warn' }
    case 'authenticated': return { label: 'Tokens required', cls: 'ok' }
    default: return { label: data.value?.security ?? '', cls: 'teal' }
  }
})

const series = (key: 'sessions' | 'subscriptions' | 'params') => (data.value?.history ?? []).map((s) => s[key])
</script>

<template>
  <div class="page">
    <div class="page-head">
      <div class="intro">
        <h1 class="h" style="font-size: 34px">Overview</h1>
        <span>Is it running, how full is it, and what needs you.</span>
      </div>
      <div v-if="data" class="row" style="gap: 8px">
        <span class="pill" :class="security.cls">{{ security.label }}</span>
        <span class="pill teal">{{ data.clustered ? 'Clustered' : 'Single server' }}</span>
      </div>
    </div>

    <p v-if="error" class="banner bad" role="alert">{{ error }}</p>

    <div v-if="health" class="banner" :class="health.kind">
      <Icon :name="health.kind === 'ok' ? 'check' : 'alert'" />
      <div class="stack" style="gap: 2px; flex: 1 1 320px">
        <span style="font-size: 18px; font-weight: 700">{{ health.title }}</span>
        <span class="dim">{{ health.detail }}</span>
      </div>
    </div>

    <div v-if="data" class="grid">
      <div class="card stack" style="gap: 8px">
        <span class="lbl">Clients connected</span>
        <span class="h" style="font-size: 36px">{{ count(data.sessions) }}</span>
        <div class="bar" role="img" :aria-label="`${room} percent of capacity`"><div :style="{ width: `${room}%`, background: room >= 90 ? 'var(--bad)' : room >= 70 ? 'var(--warn)' : 'var(--teal)' }" /></div>
        <span class="dim" style="font-size: 13px">{{ room }}% of the {{ count(data.max_sessions) }} this server takes</span>
        <Spark :values="series('sessions')" label="Clients over the last ten minutes" />
      </div>
      <div class="card stack" style="gap: 8px">
        <span class="lbl">Values held</span>
        <span class="h" style="font-size: 36px">{{ count(data.params) }}</span>
        <span class="dim" style="font-size: 13px">Params: the state late joiners receive</span>
        <Spark :values="series('params')" color="var(--blue)" label="Values held over the last ten minutes" />
      </div>
      <div class="card stack" style="gap: 8px">
        <span class="lbl">Subscriptions</span>
        <span class="h" style="font-size: 36px">{{ count(data.subscriptions) }}</span>
        <span class="dim" style="font-size: 13px">Patterns clients listen to</span>
        <Spark :values="series('subscriptions')" color="var(--violet)" label="Subscriptions over the last ten minutes" />
      </div>
      <div class="card stack" style="gap: 8px">
        <span class="lbl">Signals announced</span>
        <span class="h" style="font-size: 36px">{{ count(data.signals) }}</span>
        <span class="dim" style="font-size: 13px">What clients say they publish</span>
      </div>
    </div>

    <div v-if="data && data.notes.length" class="card stack">
      <span class="lbl">Worth a look</span>
      <div v-for="note in data.notes" :key="note.title" class="row" style="align-items: flex-start; gap: 12px; padding: 8px 0; border-top: 1px solid var(--hair)">
        <span class="pill" :class="note.level === 'warn' ? 'warn' : 'teal'">{{ note.level === 'warn' ? 'Check' : 'Note' }}</span>
        <div class="stack" style="gap: 2px; flex: 1">
          <span style="font-weight: 700">{{ note.title }}</span>
          <span class="dim">{{ note.detail }}</span>
        </div>
      </div>
    </div>

    <div v-if="data && app.advanced" class="card stack" style="gap: 6px">
      <span class="lbl">This server</span>
      <span class="m" style="font-size: 13px">name {{ data.name }} . pod {{ data.pod_id }} . {{ data.product }} {{ data.version }}</span>
    </div>

    <div v-if="data && data.sessions === 0" class="card stack">
      <span class="lbl">Nothing connected yet</span>
      <span>Point a client at this server to see it here. The <RouterLink to="/settings">settings page</RouterLink> lists every way in.</span>
    </div>
  </div>
</template>
