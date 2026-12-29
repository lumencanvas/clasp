<script setup lang="ts">
// Federation: this site's link to its hub, the sites linked here, and
// linking a new site with a key and the command its relay starts with.
import { computed, ref } from 'vue'
import Icon from '../components/Icon.vue'
import { api } from '../lib/api'
import { ago, count, duration } from '../lib/format'
import { usePoll } from '../lib/poll'
import { allows, app, has } from '../lib/session'

interface Leaf {
  hub: string
  site_id: string
  namespaces: string[]
  token: boolean
  state: 'connecting' | 'connected' | 'waiting' | 'stopped'
  since: number
  attempts: number
  problem?: string
  retry_at?: number
  hub_id?: string
  hub_namespaces: string[]
  synced: string[]
  received: number
  last_received?: number
}
interface Peer {
  session_id: string
  name: string
  router_id: string | null
  namespaces: string[]
  remote: string | null
  connected_at: number
  frames_in: number
  frames_out: number
}

const { data, error } = usePoll(() => api.get<{ leaf: Leaf | null; peers: Peer[] }>('/federation'), 3000)
const leaf = computed(() => data.value?.leaf ?? null)

const STATE: Record<Leaf['state'], { label: string; pill: string }> = {
  connected: { label: 'Connected', pill: 'ok' },
  connecting: { label: 'Connecting', pill: 'teal' },
  waiting: { label: 'Trying again', pill: 'warn' },
  stopped: { label: 'Stopped', pill: 'bad' },
}
const inSeconds = (at: number) => Math.max(0, Math.round((at - Date.now()) / 1000))

// Linking a site.
const site = ref('')
const spaces = ref('')
const days = ref('90')
const made = ref<{ token: string | null; site: string; namespaces: string[] } | null>(null)
const linkError = ref('')
const making = ref(false)

const namespaces = computed(() => {
  const typed = spaces.value.split(/[\s,]+/).map((s) => s.trim()).filter(Boolean)
  if (typed.length) return typed
  return site.value.trim() ? [`/${site.value.trim()}/**`] : []
})
const badSpace = computed(() => namespaces.value.find((n) => !n.startsWith('/')))

/** This relay's WebSocket address as another site would dial it. */
const hubUrl = computed(() => {
  const ws = app.host?.listeners.find((l) => l.name.startsWith('WebSocket'))
  if (!ws) return ''
  const port = ws.address.split(':').pop()
  const host = ws.address.startsWith('0.0.0.0') || ws.address.startsWith('[::]')
    ? (app.host?.reach.host_name ?? app.host?.reach.addresses[0] ?? 'this-relay')
    : ws.address.slice(0, ws.address.lastIndexOf(':'))
  // Behind a TLS proxy the address differs; the field takes the one sites use.
  return `${ws.name.includes('wss') ? 'wss' : 'ws'}://${host}:${port}`
})
const hub = ref('')
const hubShown = computed(() => hub.value || hubUrl.value)

async function link() {
  linkError.value = ''
  made.value = null
  making.value = true
  try {
    let token: string | null = null
    if (has('auth')) {
      const scopes = namespaces.value.flatMap((n) => [`federation:${n}`, `read:${n}`])
      const r = await api.post<{ token: string }>('/keys', {
        label: `site ${site.value.trim()}`,
        scopes,
        expires_days: days.value === 'never' ? null : Number(days.value),
      })
      token = r.token
    }
    made.value = { token, site: site.value.trim(), namespaces: namespaces.value }
  } catch (e) {
    linkError.value = (e as Error).message
  } finally {
    making.value = false
  }
}

const command = computed(() => {
  const m = made.value
  if (!m) return ''
  const lines = [
    'clasp-relay \\',
    `  --federation-hub ${hubShown.value} \\`,
    `  --federation-id ${m.site} \\`,
    ...m.namespaces.map((n) => `  --federation-namespace "${n}" \\`),
  ]
  if (m.token) lines.push(`  --federation-token ${m.token}`)
  else lines[lines.length - 1] = lines[lines.length - 1].replace(/ \\$/, '')
  return lines.join('\n')
})
</script>

<template>
  <div class="page">
    <div class="page-head">
      <div class="intro">
        <h1 class="h" style="font-size: 34px">Federation</h1>
        <span>Separate sites, each with its own relay and clients, sharing chosen parts of the address space through a hub. A site keeps working when its link is down.</span>
      </div>
    </div>
    <p v-if="error" class="error">{{ error }}</p>

    <div v-if="!has('federation_hub')" class="banner warn">
      <Icon name="alert" />
      <span>This relay was built without federation, so it neither links to a hub nor takes sites. Rebuild it with the <code>federation</code> feature (in <code>full</code>).</span>
    </div>

    <section v-if="leaf" class="card stack" style="gap: 12px">
      <div class="row" style="justify-content: space-between">
        <span class="lbl">This site's link to its hub</span>
        <span :class="['pill', STATE[leaf.state].pill]">{{ STATE[leaf.state].label }}</span>
      </div>
      <div class="row" style="gap: 28px; flex-wrap: wrap">
        <div class="stack"><span class="lbl">Hub</span><span class="m">{{ leaf.hub }}</span></div>
        <div class="stack"><span class="lbl">This site</span><span class="m">{{ leaf.site_id }}</span></div>
        <div class="stack"><span class="lbl">Since</span><span>{{ ago(leaf.since) }}</span></div>
        <div class="stack"><span class="lbl">Received</span><span class="m">{{ count(leaf.received) }}<template v-if="leaf.last_received">, last {{ ago(leaf.last_received) }}</template></span></div>
      </div>
      <div v-if="leaf.problem" :class="['banner', leaf.state === 'stopped' ? 'bad' : 'warn']">
        <Icon name="alert" />
        <span>
          {{ leaf.problem }}.
          <template v-if="leaf.state === 'waiting' && leaf.retry_at">Trying again in {{ duration(inSeconds(leaf.retry_at)) }} ({{ leaf.attempts }} {{ leaf.attempts === 1 ? 'try' : 'tries' }} so far).</template>
          <template v-if="leaf.state === 'stopped'">Restart the relay to try again.</template>
          <template v-if="!leaf.token"> No token is given to the hub: a hub that checks tokens refuses this site. Set <code>--federation-token</code> on <RouterLink to="/settings">Settings</RouterLink>.</template>
        </span>
      </div>
      <table class="t">
        <tbody>
          <tr><td>Namespaces this site declared</td><td class="m">{{ leaf.namespaces.join(', ') }}</td></tr>
          <tr v-if="leaf.hub_id"><td>Session at the hub</td><td class="m">{{ leaf.hub_id }}</td></tr>
          <tr v-if="leaf.hub_namespaces.length"><td>Namespaces the hub declared</td><td class="m">{{ leaf.hub_namespaces.join(', ') }}</td></tr>
          <tr v-if="leaf.synced.length"><td>Snapshot received for</td><td class="m">{{ leaf.synced.join(', ') }}</td></tr>
        </tbody>
      </table>
      <span class="dim" style="font-size: 13px">The hub sends this site the writes under its namespaces. Writes made here stay here: a site sends nothing back to the hub.</span>
    </section>

    <section v-if="has('federation_hub')" class="card stack" style="gap: 10px">
      <span class="lbl">Sites linked to this relay</span>
      <div v-if="data && data.peers.length" style="overflow-x: auto">
        <table class="t" style="min-width: 640px">
          <thead><tr><th scope="col">Site</th><th scope="col">Namespaces</th><th scope="col">From</th><th scope="col">Linked</th><th scope="col" style="text-align: right">Sent to it</th></tr></thead>
          <tbody>
            <tr v-for="p in data.peers" :key="p.session_id">
              <td class="m"><RouterLink :to="`/clients?id=${encodeURIComponent(p.session_id)}`">{{ p.router_id ?? p.name }}</RouterLink></td>
              <td class="m">{{ p.namespaces.length ? p.namespaces.join(', ') : 'none declared yet' }}</td>
              <td class="m">{{ p.remote ?? '' }}</td>
              <td>{{ ago(p.connected_at) }}</td>
              <td class="m" style="text-align: right">{{ count(p.frames_out) }}</td>
            </tr>
          </tbody>
        </table>
      </div>
      <div v-else-if="data" class="empty">No site is linked now. A site links by starting its relay with <code>--federation-hub</code> set to this relay.</div>
    </section>

    <section v-if="has('federation_hub') && allows('mint')" class="card stack" style="gap: 12px">
      <span class="lbl">Link a site</span>
      <span class="dim" style="font-size: 13px">Name the site and the part of the address space it gets. {{ has('auth') ? 'This makes a key that lets the site receive only those namespaces, and the command its relay starts with.' : 'This gives the command its relay starts with.' }}</span>
      <div v-if="!has('auth')" class="banner warn">
        <Icon name="alert" />
        <span>This relay checks no tokens, so any relay that reaches it can link as a site and receive what it asks for. Start it with <code>--auth-port</code> to require a key.</span>
      </div>
      <form class="stack" style="gap: 10px" @submit.prevent="link">
        <div class="row" style="gap: 8px; flex-wrap: wrap; align-items: flex-end">
          <label class="stack" style="gap: 4px; flex: 0 1 200px">
            <span class="dim" style="font-size: 12px">Site id</span>
            <input v-model="site" class="in m" placeholder="site-a" spellcheck="false" required pattern="[A-Za-z0-9._-]+" title="Letters, digits, dots, dashes and underscores" />
          </label>
          <label class="stack" style="gap: 4px; flex: 1 1 260px">
            <span class="dim" style="font-size: 12px">Namespaces</span>
            <input v-model="spaces" class="in m" :placeholder="site.trim() ? `/${site.trim()}/**` : '/site-a/**'" spellcheck="false" />
          </label>
          <label v-if="has('auth')" class="stack" style="gap: 4px">
            <span class="dim" style="font-size: 12px">Key lasts</span>
            <select v-model="days" class="in"><option value="30">30 days</option><option value="90">90 days</option><option value="365">A year</option><option value="never">Until revoked</option></select>
          </label>
        </div>
        <label class="stack" style="gap: 4px">
          <span class="dim" style="font-size: 12px">This relay, as the site reaches it</span>
          <input v-model="hub" class="in m" :placeholder="hubUrl" spellcheck="false" />
        </label>
        <p v-if="badSpace" class="error" style="margin: 0">A namespace starts with /, such as /{{ site.trim() || 'site-a' }}/**.</p>
        <p v-if="linkError" class="error" style="margin: 0">{{ linkError }}</p>
        <div><button class="btn p" type="submit" :disabled="making || !site.trim() || !namespaces.length || !!badSpace">{{ has('auth') ? 'Make the key and command' : 'Make the command' }}</button></div>
      </form>
      <template v-if="made">
        <span class="dim" style="font-size: 13px">Start the site's relay with this.{{ made.token ? ' The key is shown once; revoke it on Access to unlink the site.' : '' }}</span>
        <pre class="m" style="margin: 0; padding: 12px; border: 1px solid var(--line); overflow-x: auto; user-select: all">{{ command }}</pre>
      </template>
    </section>

    <section class="card stack" style="gap: 8px">
      <span class="lbl">Cluster or federation?</span>
      <span style="font-size: 14px; line-height: 1.6">A <RouterLink to="/cluster">cluster</RouterLink> is several pods of one relay behind one address, sharing everything over NATS, for more clients than one server holds. Federation links separate sites over the internet, each with its own clients, sharing only the namespaces each declares.</span>
      <span class="dim" style="font-size: 13px">More in <code>docs/server/federation.md</code>.</span>
    </section>
  </div>
</template>
