<script setup lang="ts">
// This pod and the cluster it is on: the shared bus, the pods it hears and
// the cluster settings. On a relay on its own: what a cluster adds, and
// what size of server the expected load needs, from measured runs.
import { computed, ref } from 'vue'
import Icon from '../components/Icon.vue'
import { api, type Overview } from '../lib/api'
import { SIZES, fit } from '../lib/capacity'
import { count } from '../lib/format'
import { usePoll } from '../lib/poll'
import { app } from '../lib/session'

interface Pod { pod_id: string; heard_ms_ago: number; alive: boolean }
interface Bus {
  connected: boolean
  reconnects: number
  slow_consumer_events: number
  dropped_publishes: number
  stale_publishes: number
  subjects: number
  state_sync: boolean
  pods: Pod[]
}
interface ClusterBody { pod_id: string; bus: Bus | null }

const { data, error } = usePoll(() => api.get<ClusterBody>('/cluster'), 3000)
const { data: overview } = usePoll(() => api.get<Overview>('/overview?window=1h'), 15000)

const bus = computed(() => data.value?.bus ?? null)
const alive = computed(() => (bus.value?.pods ?? []).filter((p) => p.alive).length)
const losses = computed(() => {
  const b = bus.value
  return b ? b.slow_consumer_events + b.dropped_publishes + b.stale_publishes : 0
})
const heard = (ms: number) => (ms < 1500 ? 'just now' : `${Math.round(ms / 1000)} s ago`)

/** The cluster's settings that are set, from the host. */
const settings = computed(() =>
  (app.host?.settings ?? []).filter((s) => s.section === 'Cluster' && s.value !== '' && s.value !== 'false'),
)

// Sizing.
const samples = computed(() => overview.value?.history ?? [])
const peakOut = computed(() => Math.max(0, ...samples.value.map((s) => s.frames_out)))
/** The relay started within the hour, so the busiest figure covers less. */
const young = computed(() => (overview.value ? Date.now() / 1000 - overview.value.since < 3600 : false))
const clients = ref<number>(1000)
const perClient = ref<number>(2)
const deliveries = computed(() => Math.max(0, clients.value) * Math.max(0, perClient.value))
const size = computed(() => fit(clients.value, deliveries.value))
const maxSessions = computed(() => overview.value?.max_sessions ?? 0)
</script>

<template>
  <div class="page">
    <div class="page-head">
      <div class="intro">
        <h1 class="h" style="font-size: 34px">Cluster</h1>
        <span>One relay, or several pods behind one address that share their values and messages over NATS.</span>
      </div>
      <span v-if="data" class="pill teal">{{ bus ? 'Clustered' : 'Single server' }}</span>
    </div>
    <p v-if="error" class="error">{{ error }}</p>

    <template v-if="data && bus">
      <div class="row card" style="gap: 28px; flex-wrap: wrap">
        <div class="stack"><span class="lbl">This pod</span><span class="m">{{ data.pod_id }}</span></div>
        <div class="stack">
          <span class="lbl">NATS</span>
          <span :class="['pill', bus.connected ? 'ok' : 'bad']">{{ bus.connected ? 'Connected' : 'Not connected' }}</span>
        </div>
        <div class="stack"><span class="lbl">Other pods</span><span class="m">{{ alive }} alive</span></div>
        <div class="stack"><span class="lbl">Reconnects</span><span class="m">{{ count(bus.reconnects) }}</span></div>
        <div class="stack"><span class="lbl">Bus subjects held</span><span class="m">{{ count(bus.subjects) }}</span></div>
        <div class="stack"><span class="lbl">Values from other pods</span><span>{{ bus.state_sync ? 'Asked for on subscribe' : 'Off' }}</span></div>
      </div>

      <div v-if="!bus.connected" class="banner bad">
        <Icon name="alert" />
        <span>This pod has lost NATS. Its own clients still reach each other, but not the clients of other pods. When NATS is back it sends each address's latest value and the events younger than <code>--nats-max-event-age</code>, and drops the rest.</span>
      </div>
      <div v-if="losses" class="banner warn">
        <Icon name="alert" />
        <span>Since it started, this pod lost {{ count(bus.slow_consumer_events) }} batches because it fell behind NATS, dropped {{ count(bus.dropped_publishes) }} signals NATS could not take, and dropped {{ count(bus.stale_publishes) }} held signals as stale. See <RouterLink to="/settings">Settings</RouterLink> for <code>--nats-max-event-age</code>, or give this pod more CPU.</span>
      </div>

      <section class="card stack" style="gap: 10px">
        <span class="lbl">Pods this one hears</span>
        <span class="dim" style="font-size: 13px">Every pod sends a beat on NATS every 3 seconds. One not heard for 10 seconds is taken as gone, and the values it wrote are answered for by the others.</span>
        <table v-if="bus.pods.length" class="t">
          <thead><tr><th scope="col">Pod</th><th scope="col">Last heard</th><th scope="col">State</th></tr></thead>
          <tbody>
            <tr v-for="p in bus.pods" :key="p.pod_id">
              <td class="m">{{ p.pod_id }}</td>
              <td class="m">{{ heard(p.heard_ms_ago) }}</td>
              <td><span :class="['pill', p.alive ? 'ok' : 'warn']">{{ p.alive ? 'Alive' : 'Gone' }}</span></td>
            </tr>
          </tbody>
        </table>
        <div v-else class="empty">No other pod has been heard. A cluster of one still works; start another pod with the same <code>--nats-url</code>.</div>
      </section>

      <section v-if="settings.length" class="card stack" style="gap: 10px">
        <span class="lbl">How this cluster is set up</span>
        <table class="t">
          <tbody>
            <tr v-for="s in settings" :key="s.flag"><td>{{ s.label }}</td><td class="m">{{ s.value }}</td><td class="m dim">{{ s.flag }}</td></tr>
          </tbody>
        </table>
        <span class="dim" style="font-size: 13px">Change them on <RouterLink to="/settings">Settings</RouterLink>. Every pod needs the same cluster settings.</span>
      </section>

      <section class="card stack" style="gap: 8px">
        <span class="lbl">When something fails (measured on a 5 pod test cluster)</span>
        <ul class="dim" style="margin: 0; padding-left: 18px; font-size: 13px; line-height: 1.6">
          <li>A NATS server killed: 99% of messages delivered, and every pod back in step within 24 ms of reconnecting.</li>
          <li>A pod cut off from NATS for 60 seconds: when the cut healed it sent each address's latest value once and dropped the older ones, and every pod agreed within 24 ms.</li>
        </ul>
        <span class="dim" style="font-size: 12px">From <code>tools/clasp-bench/results/2026-12-18-d4</code>.</span>
      </section>
    </template>

    <template v-else-if="data">
      <div class="row card" style="gap: 28px; flex-wrap: wrap">
        <div class="stack"><span class="lbl">This relay</span><span class="m">{{ data.pod_id }}</span></div>
        <div v-if="overview" class="stack"><span class="lbl">Clients now</span><span class="m">{{ count(overview.sessions) }} of {{ maxSessions ? count(maxSessions) : 'no limit' }}</span></div>
        <div v-if="samples.length" class="stack"><span class="lbl">{{ young ? 'Busiest since it started' : 'Busiest in the last hour' }}</span><span class="m">{{ count(Math.round(peakOut)) }} messages out a second</span></div>
      </div>
      <section class="card stack" style="gap: 8px">
        <span class="lbl">When to run a cluster</span>
        <span style="font-size: 14px; line-height: 1.6">One relay on one server holds tens of thousands of clients (see below). Run a cluster when one server is not enough, or when clients must stay connected while a server restarts. Each pod is this same relay started with <code>--nats-url</code>, behind one load balancer; values are shared with <code>--state-backend kv</code>.</span>
        <span class="dim" style="font-size: 13px">To link separate sites, each with its own relay, use <RouterLink to="/federation">Federation</RouterLink> instead. The cluster guide is <code>docs/deployment/cluster.md</code>.</span>
      </section>
    </template>

    <section class="card stack" style="gap: 12px">
      <span class="lbl">What size of server</span>
      <span class="dim" style="font-size: 13px">How many clients, and how many messages each receives a second. One message sent to 50 subscribers is 50 deliveries.</span>
      <div class="row" style="gap: 8px; flex-wrap: wrap; align-items: flex-end">
        <label class="stack" style="gap: 4px">
          <span class="dim" style="font-size: 12px">Clients</span>
          <input v-model.number="clients" class="in m" type="number" min="0" step="1000" style="width: 160px" />
        </label>
        <label class="stack" style="gap: 4px">
          <span class="dim" style="font-size: 12px">Messages each receives a second</span>
          <input v-model.number="perClient" class="in m" type="number" min="0" step="0.5" style="width: 160px" />
        </label>
        <span class="m" style="padding-bottom: 10px">= {{ count(deliveries) }} deliveries a second</span>
      </div>
      <div v-if="size" class="banner ok" role="status">
        <Icon name="check" />
        <span>One relay on a <b>{{ size.name }}</b> ({{ size.cpu }} vCPU, {{ size.memory }}) holds this, from {{ size.clientsBasis === 'measured' && size.deliveriesBasis === 'measured' ? 'measured runs' : 'estimates worked out from measured runs' }}.<template v-if="maxSessions && clients > maxSessions"> Raise <code>--max-sessions</code> from {{ count(maxSessions) }} first.</template></span>
      </div>
      <div v-else class="banner warn" role="status">
        <Icon name="alert" />
        <span>More than one relay on the largest size measured or estimated here. Run a cluster: divide the clients among pods, each sized from the table.</span>
      </div>
      <div style="overflow-x: auto">
        <table class="t" style="min-width: 640px">
          <thead><tr><th scope="col">Server</th><th scope="col">Clients</th><th scope="col">Deliveries a second, p99 under about 50 ms</th><th scope="col">At saturation</th></tr></thead>
          <tbody>
            <tr v-for="s in SIZES" :key="s.name" :style="size?.name === s.name ? 'font-weight: 700' : ''">
              <td>{{ s.name }} <span class="dim">{{ s.cpu }} vCPU, {{ s.memory }}</span></td>
              <td class="m">{{ count(s.clients) }} <span :class="['pill', s.clientsBasis === 'measured' ? 'teal' : '']">{{ s.clientsBasis }}</span></td>
              <td class="m">{{ count(s.deliveries) }} <span :class="['pill', s.deliveriesBasis === 'measured' ? 'teal' : '']">{{ s.deliveriesBasis }}</span></td>
              <td class="m">{{ count(s.saturation) }}</td>
            </tr>
          </tbody>
        </table>
      </div>
      <span class="dim" style="font-size: 12px">Plain WebSocket, one relay per server, measured on DigitalOcean in December 2026 (CLASP 5.0); prices as they were then. Behind a TLS proxy on the same server, count more memory per client. From <code>docs/deployment/capacity.md</code>.</span>
    </section>
  </div>
</template>
