<script setup lang="ts">
// Every way into the relay: where it listens, who can reach it, what
// protects it, how many clients use it now. And where a message that comes
// in by one of them lands in the address space, with who hears it.
import { computed, onMounted, ref, shallowRef } from 'vue'
import Icon from '../components/Icon.vue'
import ValueDetail from '../components/ValueDetail.vue'
import { api, type Param, type Session } from '../lib/api'
import type { BridgesBody } from '../lib/bridges'
import { channelSource, clasp, mqttSource, oscSource, reachOf, transportOf, unguarded, type Source } from '../lib/doors'
import { usePoll } from '../lib/poll'
import { app, has, loadHost } from '../lib/session'

const { data: sessions } = usePoll(() => api.get<Session[]>('/sessions'), 5000)
const bridges = shallowRef<BridgesBody | null>(null)
onMounted(async () => {
  await loadHost()
  if (has('bridges')) bridges.value = await api.get<BridgesBody>('/bridges').catch(() => null)
})

const using = computed(() => {
  const n = new Map<string, number>()
  for (const s of sessions.value ?? []) if (s.transport && !s.internal) n.set(s.transport, (n.get(s.transport) ?? 0) + 1)
  return n
})

const doors = computed(() =>
  (app.host?.listeners ?? [])
    .map((l) => {
      const reach = reachOf(l.address)
      const transport = transportOf(l.name)
      return { ...l, reach, clients: transport ? using.value.get(transport) ?? 0 : null, open: reach.rank > 1 && unguarded(l) }
    })
    .sort((a, b) => b.reach.rank - a.reach.rank),
)
const openWide = computed(() => doors.value.filter((d) => d.open))

const setting = (flag: string) => app.host?.settings.find((s) => s.flag === flag)?.value ?? ''
const sources = computed<Source[]>(() => {
  const out: Source[] = [clasp]
  const listens = (p: string) => app.host?.listeners.some((l) => l.name.toLowerCase().startsWith(p))
  if (listens('mqtt')) out.push(mqttSource('door-mqtt', 'The MQTT door', setting('--mqtt-namespace') || '/mqtt'))
  if (listens('osc')) out.push(oscSource('door-osc', 'The OSC door', setting('--osc-namespace') || '/osc'))
  for (const b of bridges.value?.bridges ?? []) {
    if (b.settings.enabled === false) continue
    const p = bridges.value?.protocols.find((x) => x.name === b.settings.protocol)
    const ns = b.status?.namespace ?? (b.settings.options?.namespace as string | undefined) ?? p?.namespace ?? ''
    const label = `Bridge ${b.settings.id} (${p?.title ?? b.settings.protocol})`
    const key = `bridge-${b.settings.id}`
    if (b.settings.protocol === 'osc') out.push(oscSource(key, label, ns, true))
    else if (b.settings.protocol === 'mqtt') out.push(mqttSource(key, label, ns, true))
    else if (['artnet', 'sacn', 'dmx'].includes(b.settings.protocol)) out.push(channelSource(key, label, ns))
  }
  return out
})

const sourceKey = ref('clasp')
const input = ref('')
const source = computed(() => sources.value.find((s) => s.key === sourceKey.value) ?? clasp)
const landed = computed(() => (input.value.trim() ? source.value.land(input.value.trim()) : null))
const shown = ref('')
const param = shallowRef<Param | null>(null)

async function look() {
  const l = landed.value
  if (!l || !('address' in l)) return
  shown.value = l.address
  param.value = null
  const body = await api.get<{ params: Param[] }>(`/params?pattern=${encodeURIComponent(l.address)}&limit=1`).catch(() => ({ params: [] }))
  param.value = body.params.find((p) => p.address === l.address) ?? null
}
</script>

<template>
  <div class="page">
    <div class="page-head">
      <div class="intro">
        <h1 class="h" style="font-size: 34px">Ways in</h1>
        <span>Every door into this relay: who can reach it, what they must hold, and how many clients use it now. Then where a message that comes in lands.</span>
      </div>
    </div>

    <div v-if="openWide.length" class="banner warn">
      <Icon name="alert" />
      <div class="stack" style="gap: 4px">
        <b>{{ openWide.length === 1 ? 'One door is' : `${openWide.length} doors are` }} open to the network with nothing asked.</b>
        <span>{{ openWide.map((d) => d.name).join(', ') }}: anyone who can reach {{ openWide.length === 1 ? 'it' : 'them' }} may read and write. Fine on a closed show network; turn on sign-in (<code>--auth-port</code>) or listen on 127.0.0.1 anywhere else.</span>
      </div>
    </div>

    <div class="card" style="padding: 0; overflow-x: auto">
      <table class="t" style="min-width: 720px">
        <thead>
          <tr><th scope="col">Door</th><th scope="col">Listens at</th><th scope="col">Who can reach it</th><th scope="col">What it asks for</th><th scope="col" style="text-align: right">Clients now</th></tr>
        </thead>
        <tbody>
          <tr v-for="d in doors" :key="d.name + d.address">
            <td><b>{{ d.name }}</b> <span class="dim m" style="font-size: 11px">{{ d.protocol }}</span></td>
            <td class="m">{{ d.address }}</td>
            <td><span class="pill" :class="d.reach.rank === 1 ? 'ok' : d.open ? 'warn' : 'teal'">{{ d.reach.words }}</span></td>
            <td>{{ d.protected_by }}</td>
            <td class="m" style="text-align: right">
              <RouterLink v-if="d.clients" to="/clients">{{ d.clients }}</RouterLink>
              <span v-else-if="d.clients === 0" class="dim">0</span>
            </td>
          </tr>
        </tbody>
      </table>
    </div>
    <p class="dim" style="font-size: 12px; margin: 0">
      Change where a door listens on <RouterLink to="/settings">Settings</RouterLink>.
      <template v-if="has('bridges')"> Bridges the relay runs open their own ports: see <RouterLink to="/bridges">Bridges</RouterLink>.</template>
    </p>

    <div class="card stack" style="gap: 12px">
      <span class="lbl">Where does it land</span>
      <span class="dim" style="font-size: 13px">Pick how a message comes in and give its own address: the address it becomes here, its value, who hears it and who may change it.</span>
      <form class="row" style="gap: 8px; flex-wrap: wrap" @submit.prevent="look">
        <select v-model="sourceKey" class="in" style="flex: 0 1 260px" aria-label="How it comes in" @change="input = ''">
          <option v-for="s in sources" :key="s.key" :value="s.key">{{ s.label }}</option>
        </select>
        <input v-model="input" class="in m" style="flex: 1 1 240px" :placeholder="source.example" :aria-label="source.asks" spellcheck="false" />
        <button class="btn p" type="submit" :disabled="!landed || !('address' in landed)">Look</button>
      </form>
      <template v-if="landed">
        <p v-if="'problem' in landed" class="error" style="margin: 0">{{ landed.problem }}</p>
        <div v-else class="stack" style="gap: 2px">
          <span>Lands at <b class="m">{{ landed.address }}</b></span>
          <span v-if="landed.note" class="dim" style="font-size: 12px">{{ landed.note }}</span>
        </div>
      </template>
      <div v-if="shown" class="row" style="gap: 12px; font-size: 12px">
        <RouterLink :to="`/tap?patterns=${encodeURIComponent(shown)}`">Watch it</RouterLink>
        <RouterLink :to="`/addresses?at=${encodeURIComponent(shown)}`">Open in Address space</RouterLink>
      </div>
      <ValueDetail v-if="shown" :key="shown" :address="shown" :param="param" @close="shown = ''" @changed="look" />
    </div>
  </div>
</template>
