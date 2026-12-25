<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import Confirm from '../components/Confirm.vue'
import { api, type Session, type SessionDetail } from '../lib/api'
import { count, date, duration, speaks } from '../lib/format'
import { usePoll } from '../lib/poll'
import { app, can } from '../lib/session'

const { data, error, reload } = usePoll(() => api.get<Session[]>('/sessions'), 3000)
const query = ref('')
const transport = ref('all')
const showInternal = ref(false)
const picked = ref<string | null>(null)
const detail = ref<SessionDetail | null>(null)
const detailError = ref('')
const reason = ref('')
const notice = ref('')

const visible = computed(() => (data.value ?? []).filter((s) => showInternal.value || !s.internal))

const chips = computed(() => {
  const counts = new Map<string, number>()
  for (const s of visible.value) counts.set(s.transport ?? 'other', (counts.get(s.transport ?? 'other') ?? 0) + 1)
  return [{ key: 'all', label: 'All', n: visible.value.length }, ...[...counts].map(([key, n]) => ({ key, label: speaks(key), n }))]
})

const rows = computed(() => {
  const q = query.value.trim().toLowerCase()
  return visible.value.filter((s) => {
    if (transport.value !== 'all' && (s.transport ?? 'other') !== transport.value) return false
    if (!q) return true
    return [s.name, s.subject ?? '', s.address ?? '', s.id, ...s.scopes].some((t) => t.toLowerCase().includes(q))
  })
})

async function loadDetail(id: string) {
  detailError.value = ''
  try {
    detail.value = await api.get<SessionDetail>(`/sessions/${encodeURIComponent(id)}`)
  } catch (e) {
    detail.value = null
    detailError.value = (e as Error).message
  }
}

watch(picked, (id) => {
  reason.value = ''
  if (id) {
    notice.value = ''
    void loadDetail(id)
  } else {
    detail.value = null
  }
})

async function disconnect() {
  if (!detail.value) return
  try {
    await api.post(`/sessions/${encodeURIComponent(detail.value.id)}/disconnect`, { reason: reason.value })
    notice.value = `${detail.value.subject ?? detail.value.name} was disconnected. It may reconnect unless its token is revoked.`
    picked.value = null
    await reload()
  } catch (e) {
    detailError.value = (e as Error).message
  }
}

function expires(at: number | null): string {
  if (!at) return 'Never'
  const left = at - Date.now() / 1000
  return left <= 0 ? 'Expired' : `In ${duration(Math.round(left))}`
}
</script>

<template>
  <div class="page">
    <div class="page-head">
      <div class="intro">
        <h1 class="h" style="font-size: 34px">Clients</h1>
        <span>Everything connected right now, whatever it speaks. Pick one to see what it listens to and what it may touch.</span>
      </div>
    </div>

    <p v-if="error" class="banner bad" role="alert">{{ error }}</p>
    <p v-if="notice" class="banner ok" role="status">{{ notice }}</p>

    <div class="row">
      <label for="cq" class="lbl">Filter</label>
      <input id="cq" v-model="query" class="in" style="flex: 1 1 260px; width: auto" placeholder="name, user, address, scope or id" />
      <div class="row" style="gap: 6px">
        <button v-for="c in chips" :key="c.key" class="btn" :aria-pressed="transport === c.key" :style="transport === c.key ? 'background: var(--ink); color: var(--paper)' : ''" @click="transport = c.key">
          {{ c.label }} <span style="opacity: .75">{{ c.n }}</span>
        </button>
      </div>
      <label v-if="app.advanced" class="row m" style="gap: 6px; font-size: 12px"><input v-model="showInternal" type="checkbox" /> Show built-in sessions</label>
    </div>

    <div class="row" style="align-items: flex-start; gap: 16px">
      <div class="card scroll" style="flex: 3 1 600px; min-width: 0; padding: 0; max-height: 70vh">
        <table class="t" style="min-width: 680px">
          <thead>
            <tr>
              <th scope="col">Client</th>
              <th scope="col">Speaks</th>
              <th scope="col">Subs</th>
              <th scope="col">Connected</th>
              <th scope="col">Idle</th>
              <th scope="col">Dropped</th>
              <th v-if="app.advanced" scope="col">From</th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="s in rows" :key="s.id" class="pick" :aria-selected="picked === s.id" tabindex="0" @click="picked = s.id" @keydown.enter="picked = s.id">
              <td>
                <div class="stack" style="gap: 1px">
                  <span style="font-weight: 700">{{ s.subject ?? s.name }}</span>
                  <span class="m dim" style="font-size: 11px">{{ s.subject ? s.name : s.authenticated ? 'signed in' : 'no token' }}</span>
                </div>
              </td>
              <td>{{ speaks(s.transport) }}</td>
              <td class="m">{{ count(s.subscriptions) }}</td>
              <td class="m">{{ duration(s.connected_s) }}</td>
              <td class="m">{{ duration(s.idle_s) }}</td>
              <td class="m" :style="{ color: s.dropped ? 'var(--warn)' : 'var(--dim)' }">{{ count(s.dropped) }}</td>
              <td v-if="app.advanced" class="m dim">{{ s.address ?? '' }}</td>
            </tr>
          </tbody>
        </table>
        <div v-if="data && !rows.length" class="empty">{{ data.length ? 'Nothing matches the filter.' : 'No clients are connected.' }}</div>
      </div>

      <aside v-if="picked" class="card stack" style="flex: 1 1 320px; min-width: 280px; gap: 14px; box-shadow: 4px 4px 0 var(--sh)">
        <div class="row" style="justify-content: space-between">
          <span class="lbl">Client</span>
          <button class="btn sm" aria-label="Close" @click="picked = null">Close</button>
        </div>
        <p v-if="detailError" class="error">{{ detailError }}</p>
        <template v-if="detail">
          <div class="stack" style="gap: 2px">
            <span class="h" style="font-size: 22px; text-transform: none">{{ detail.subject ?? detail.name }}</span>
            <span class="m dim" style="font-size: 12px">{{ detail.name }} . {{ speaks(detail.transport) }} {{ detail.address ?? '' }}</span>
          </div>
          <div class="stack" style="gap: 6px">
            <span class="lbl">May touch</span>
            <div class="row" style="gap: 6px">
              <span v-for="scope in detail.scopes" :key="scope" class="pill teal">{{ scope }}</span>
              <span v-if="!detail.scopes.length" class="dim">{{ detail.authenticated ? 'Nothing' : 'Everything: this server needs no token' }}</span>
            </div>
          </div>
          <div class="stack" style="gap: 6px">
            <span class="lbl">Listens to</span>
            <div v-for="sub in detail.subscription_list" :key="sub.id" class="row m" style="gap: 8px; font-size: 13px">
              <code>{{ sub.pattern }}</code>
              <span v-for="t in sub.types" :key="t" class="pill" :class="t">{{ t }}</span>
            </div>
            <span v-if="!detail.subscription_list.length" class="dim">No subscriptions.</span>
          </div>
          <div class="grid" style="grid-template-columns: 1fr 1fr; gap: 10px">
            <div class="stack" style="gap: 2px"><span class="lbl">Token expires</span><span class="m">{{ expires(detail.token_expires_at) }}</span></div>
            <div class="stack" style="gap: 2px"><span class="lbl">Dropped</span><span class="m">{{ count(detail.dropped) }}</span></div>
            <div v-if="app.advanced" class="stack" style="gap: 2px; grid-column: span 2"><span class="lbl">Session id</span><span class="m" style="font-size: 12px; word-break: break-all">{{ detail.id }}</span></div>
            <div v-if="app.advanced && detail.features.length" class="stack" style="gap: 2px; grid-column: span 2"><span class="lbl">Features</span><span class="m" style="font-size: 12px">{{ detail.features.join(', ') }}</span></div>
            <div v-if="app.advanced && detail.token_expires_at" class="stack" style="gap: 2px; grid-column: span 2"><span class="lbl">Expiry time</span><span class="m" style="font-size: 12px">{{ date(detail.token_expires_at) }}</span></div>
          </div>
          <div v-if="can('operator') && !detail.internal" class="stack" style="gap: 8px; border-top: 1.5px solid var(--line); padding-top: 14px">
            <label class="field">
              <span class="lbl">Reason, shown to the client</span>
              <input v-model="reason" class="in" maxlength="200" placeholder="optional" />
            </label>
            <Confirm label="Disconnect" confirm="Disconnect now" danger @yes="disconnect" />
          </div>
        </template>
      </aside>
    </div>
  </div>
</template>
