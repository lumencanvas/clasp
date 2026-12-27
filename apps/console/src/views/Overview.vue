<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import DayZero from '../components/DayZero.vue'
import Icon from '../components/Icon.vue'
import Spark from '../components/Spark.vue'
import TrafficChart from '../components/TrafficChart.vue'
import { api, type Change, type Overview, type Window } from '../lib/api'
import { ago, bytes, count, date, duration, rate } from '../lib/format'
import { usePoll } from '../lib/poll'
import { allows, app } from '../lib/session'

const windows: { key: Window; label: string; words: string; secs: number }[] = [
  { key: '1h', label: '1 h', words: 'the last hour', secs: 3600 },
  { key: '24h', label: '24 h', words: 'the last day', secs: 86400 },
  { key: '7d', label: '7 d', words: 'the last week', secs: 604800 },
]
const saved = localStorage.getItem('clasp.window')
const win = ref<Window>(windows.some((w) => w.key === saved) ? (saved as Window) : '1h')
const chosen = computed(() => windows.find((w) => w.key === win.value) ?? windows[0])

const { data, error, reload } = usePoll(() => api.get<Overview>(`/overview?window=${win.value}`), 5000)
watch(win, (w) => {
  localStorage.setItem('clasp.window', w)
  void reload()
})

const { data: changes } = usePoll(
  () => (allows('see_changes') ? api.get<{ changes: Change[] }>('/changes') : Promise.resolve(null)),
  15000,
)

const minute = (epochSeconds: number) => new Date(epochSeconds * 1000).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' })

const room = computed(() => {
  const o = data.value
  if (!o || !o.max_sessions) return 0
  return Math.min(100, Math.round((o.sessions / o.max_sessions) * 100))
})

// What the window adds up to. Rates are per second over each sample's span.
const totals = computed(() => {
  const h = data.value?.history ?? []
  return {
    in: h.reduce((n, s) => n + s.frames_in * s.span, 0),
    out: h.reduce((n, s) => n + s.frames_out * s.span, 0),
    dropped: h.reduce((n, s) => n + s.dropped, 0),
  }
})

// History is held in memory: say so when it is shorter than the window.
const shortHistory = computed(() => {
  const o = data.value
  if (!o) return ''
  const have = Date.now() / 1000 - o.since
  if (have >= chosen.value.secs) return ''
  return `History starts when the console started, ${duration(Math.round(have))} ago at ${minute(o.since)}. A restart starts it again.`
})

interface Need { title: string; detail: string; to?: string; link?: string; level: 'warn' | 'bad' }

const needs = computed<Need[]>(() => {
  const o = data.value
  if (!o) return []
  const out: Need[] = []
  if (room.value >= 90) {
    out.push({ level: 'bad', title: 'Nearly full', detail: `${count(o.sessions)} of ${count(o.max_sessions)} client slots are taken. New clients are refused at the limit.`, to: '/settings?flag=--max-sessions', link: 'See the limit' })
  } else if (room.value >= 70) {
    out.push({ level: 'warn', title: 'Getting full', detail: `${room.value}% of the client slots are taken.`, to: '/settings?flag=--max-sessions', link: 'See the limit' })
  }
  const slow = o.slowest
  if (slow && (slow.dropped > 0 || slow.queued >= 100)) {
    out.push({ level: 'warn', title: `${slow.name || 'A client'} is falling behind`, detail: `${count(slow.queued)} messages waiting to be sent to it, ${count(slow.dropped)} dropped since it connected.`, to: `/clients?id=${encodeURIComponent(slow.id)}`, link: 'Open the client' })
  }
  if (totals.value.dropped > 0 && !(slow && slow.dropped > 0)) {
    out.push({ level: 'warn', title: 'Messages were dropped', detail: `${count(totals.value.dropped)} messages were dropped in ${chosen.value.words} for clients that could not keep up.`, to: '/clients', link: 'See the clients' })
  }
  const cpu = o.latest?.cpu ?? 0
  if (cpu >= 85) {
    out.push({ level: 'warn', title: 'CPU is busy', detail: `This relay used ${Math.round(cpu)}% of a core over the last five seconds.` })
  }
  for (const n of o.notes.filter((n) => n.level === 'warn')) {
    out.push({ level: 'warn', title: n.title, detail: n.detail })
  }
  return out
})
const notes = computed(() => data.value?.notes.filter((n) => n.level !== 'warn') ?? [])

const headline = computed(() => {
  const o = data.value
  if (!o) return null
  const t = totals.value
  const traffic = t.in || t.out
    ? `In ${chosen.value.words}: ${count(Math.round(t.in))} messages in, ${count(Math.round(t.out))} out, ${count(t.dropped)} dropped.`
    : `No messages in ${chosen.value.words}.`
  const n = needs.value.length
  if (n) {
    const bad = needs.value.some((x) => x.level === 'bad')
    return { kind: bad ? 'bad' : 'warn', title: n === 1 ? '1 thing needs you.' : `${n} things need you.`, detail: traffic }
  }
  return { kind: 'ok', title: 'Running normally.', detail: traffic }
})

const transportNames: Record<string, string> = { websocket: 'WebSocket', quic: 'QUIC', mqtt: 'MQTT', osc: 'OSC', bridge: 'Bridges', tcp: 'TCP', other: 'Other' }
const transports = computed(() => {
  const t = data.value?.transports ?? {}
  const total = Object.values(t).reduce((a, b) => a + b, 0)
  return Object.entries(t)
    .sort((a, b) => b[1] - a[1])
    .map(([k, n]) => ({ k, name: transportNames[k] ?? k, n, pct: total ? Math.round((n / total) * 100) : 0 }))
})

const series = (key: 'sessions' | 'params' | 'frames_in' | 'frames_out') => (data.value?.history ?? []).map((s) => s[key])

const words: Record<string, string> = {
  set: 'set a value', disconnect: 'disconnected a client', setup: 'set up the console', 'change-password': 'changed their password',
  'add-person': 'added a person', 'remove-person': 'removed a person', 'set-role': 'changed a role', 'rename-person': 'renamed a person',
  'set-password': 'set a password', 'reset-password': 'reset a password',
  publish: 'published an event', 'mint-key': 'made a key for', 'revoke-key': 'revoked the key for', 'forget-key': 'forgot the key for',
  'add-rule': 'added the rule', 'change-rule': 'changed the rule', 'enable-rule': 'turned on the rule', 'disable-rule': 'turned off the rule',
  'remove-rule': 'removed the rule',
  'set-log-level': 'changed the log level to', 'support-bundle': 'downloaded a support bundle for',
}
</script>

<template>
  <div class="page">
    <div class="page-head">
      <div class="intro">
        <h1 class="h" style="font-size: 34px">Overview</h1>
        <span>Is it running, how busy is it, and what needs you.</span>
      </div>
      <div class="row" style="gap: 8px">
        <span v-if="data" class="pill teal">{{ data.clustered ? 'Clustered' : 'Single server' }}</span>
        <div class="seg" role="group" aria-label="Time window">
          <button v-for="w in windows" :key="w.key" class="btn" type="button" :aria-pressed="win === w.key" @click="win = w.key">{{ w.label }}</button>
        </div>
      </div>
    </div>

    <p v-if="error" class="banner bad" role="alert">{{ error }}</p>

    <DayZero v-if="data && data.sessions === 0 && totals.in === 0" />

    <div v-if="headline" class="banner" :class="headline.kind">
      <Icon :name="headline.kind === 'ok' ? 'check' : 'alert'" />
      <div class="stack" style="gap: 2px; flex: 1 1 320px">
        <span style="font-size: 18px; font-weight: 700">{{ headline.title }}</span>
        <span class="dim">{{ headline.detail }}</span>
      </div>
    </div>

    <div v-if="data" class="grid">
      <div class="card stack" style="gap: 8px">
        <span class="lbl">Clients connected</span>
        <span class="h" style="font-size: 36px">{{ count(data.sessions) }}</span>
        <div class="bar" role="img" :aria-label="`${room} percent of capacity`"><div :style="{ width: `${room}%`, background: room >= 90 ? 'var(--bad)' : room >= 70 ? 'var(--warn)' : 'var(--teal)' }" /></div>
        <span class="dim" style="font-size: 13px">{{ room }}% of the {{ count(data.max_sessions) }} this server takes</span>
        <Spark :values="series('sessions')" :label="`Clients over ${chosen.words}`" />
      </div>
      <div class="card stack" style="gap: 8px">
        <span class="lbl">Messages in a second</span>
        <span class="h" style="font-size: 36px">{{ rate(data.latest?.frames_in ?? 0) }}</span>
        <span class="dim" style="font-size: 13px">What clients send, over the last five seconds</span>
        <Spark :values="series('frames_in')" color="var(--s1)" :label="`Messages in over ${chosen.words}`" />
      </div>
      <div class="card stack" style="gap: 8px">
        <span class="lbl">Messages out a second</span>
        <span class="h" style="font-size: 36px">{{ rate(data.latest?.frames_out ?? 0) }}</span>
        <span class="dim" style="font-size: 13px">Deliveries, replies and snapshots to clients</span>
        <Spark :values="series('frames_out')" color="var(--s2)" :label="`Messages out over ${chosen.words}`" />
      </div>
      <div class="card stack" style="gap: 8px">
        <span class="lbl">Values held</span>
        <span class="h" style="font-size: 36px">{{ count(data.params) }}</span>
        <span class="dim" style="font-size: 13px">{{ count(data.signals) }} signals announced, {{ count(data.subscriptions) }} subscriptions</span>
        <Spark :values="series('params')" color="var(--blue)" :label="`Values held over ${chosen.words}`" />
      </div>
    </div>

    <div v-if="data" class="card stack">
      <div class="row" style="justify-content: space-between">
        <span class="lbl">Traffic, {{ chosen.words }}</span>
        <span v-if="shortHistory" class="dim" style="font-size: 12px">{{ shortHistory }}</span>
      </div>
      <TrafficChart v-if="data.history.length > 1" :samples="data.history" :label="`Messages in and out a second over ${chosen.words}`" />
      <span v-else class="dim">{{ win === '1h' ? 'The first points arrive within ten seconds of the console starting.' : `The chart for this window starts once the console has run for ${win === '24h' ? 'two minutes' : 'twenty minutes'}.` }}</span>
    </div>

    <div v-if="data" class="cols">
      <section class="card stack">
        <div class="row" style="justify-content: space-between">
          <span class="lbl">Needs you</span>
          <RouterLink class="dim" style="font-size: 12px" to="/diagnostics">Run the health checks</RouterLink>
        </div>
        <span v-if="!needs.length" class="dim">Nothing right now.</span>
        <div v-for="n in needs" :key="n.title" class="row item">
          <span class="pill" :class="n.level">{{ n.level === 'bad' ? 'Act' : 'Check' }}</span>
          <div class="stack" style="gap: 2px; flex: 1 1 220px">
            <span style="font-weight: 700">{{ n.title }}</span>
            <span class="dim">{{ n.detail }}</span>
          </div>
          <RouterLink v-if="n.to" class="btn" :to="n.to">{{ n.link }}</RouterLink>
        </div>
        <div v-for="n in notes" :key="n.title" class="row item">
          <span class="pill teal">Note</span>
          <div class="stack" style="gap: 2px; flex: 1 1 220px">
            <span style="font-weight: 700">{{ n.title }}</span>
            <span class="dim">{{ n.detail }}</span>
          </div>
        </div>
      </section>

      <section class="card stack">
        <span class="lbl">How clients connect</span>
        <span v-if="!transports.length" class="dim">No clients connected.</span>
        <div v-for="t in transports" :key="t.k" class="stack" style="gap: 4px">
          <div class="row" style="justify-content: space-between"><span>{{ t.name }}</span><span class="m">{{ count(t.n) }}</span></div>
          <div class="bar" role="img" :aria-label="`${t.name}: ${t.n} clients, ${t.pct} percent`"><div :style="{ width: `${t.pct}%`, background: 'var(--teal)' }" /></div>
        </div>

        <span class="lbl" style="padding-top: 12px">Room to grow</span>
        <div class="facts">
          <div class="stack" style="gap: 2px">
            <span class="dim" style="font-size: 12px">Memory</span>
            <span class="m" style="font-weight: 700">{{ data.latest?.rss ? bytes(data.latest.rss) : 'Not reported' }}</span>
          </div>
          <div class="stack" style="gap: 2px">
            <span class="dim" style="font-size: 12px">CPU, of one core</span>
            <span class="m" style="font-weight: 700">{{ data.latest ? `${Math.round(data.latest.cpu)}%` : 'Not yet' }}</span>
          </div>
          <div class="stack" style="gap: 2px">
            <span class="dim" style="font-size: 12px">Client slots free</span>
            <span class="m" style="font-weight: 700">{{ count(Math.max(0, data.max_sessions - data.sessions)) }}</span>
          </div>
          <div class="stack" style="gap: 2px">
            <span class="dim" style="font-size: 12px">Longest send queue</span>
            <span class="m" style="font-weight: 700">{{ count(data.latest?.queue_max ?? 0) }} messages</span>
          </div>
        </div>
        <span class="dim" style="font-size: 12px">Measured on this process now. The client limit is <code>--max-sessions</code>.</span>
      </section>
    </div>

    <section v-if="changes" class="card stack">
      <div class="row" style="justify-content: space-between">
        <span class="lbl">Recent changes</span>
        <RouterLink v-if="allows('manage_people')" to="/people">Full audit log</RouterLink>
      </div>
      <span class="dim" style="font-size: 12px">Changes made through this console. Changes made to files or flags are not listed.</span>
      <span v-if="!changes.changes.length" class="dim">None yet.</span>
      <div v-for="c in changes.changes" :key="`${c.at}-${c.action}-${c.target}`" class="row item">
        <span class="m dim" style="width: 110px; font-size: 12px" :title="date(c.at)">{{ ago(c.at * 1000) }}</span>
        <span style="flex: 1 1 260px"><b>{{ c.actor }}</b> {{ words[c.action] ?? c.action }} <span class="m">{{ c.target }}</span><span v-if="c.detail" class="dim"> ({{ c.detail }})</span></span>
      </div>
    </section>

    <div v-if="data && app.advanced" class="card stack" style="gap: 6px">
      <span class="lbl">This server</span>
      <span class="m" style="font-size: 13px">name {{ data.name }} . pod {{ data.pod_id }} . {{ data.product }} {{ data.version }}</span>
    </div>
  </div>
</template>

<style scoped>
.cols { display: grid; grid-template-columns: repeat(auto-fit, minmax(340px, 1fr)); gap: 16px; align-items: start; }
.item { align-items: flex-start; gap: 12px; padding: 8px 0; border-top: 1px solid var(--hair); }
.facts { display: grid; grid-template-columns: repeat(2, 1fr); gap: 12px; }
</style>
