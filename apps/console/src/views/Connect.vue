<script setup lang="ts">
// Pick what you have, get the exact lines with this relay's address filled
// in, and see it arrive. The addresses offered are the ones a device can
// really use: a listener on 0.0.0.0 is shown as this machine's network
// addresses and host name, one on 127.0.0.1 as this machine only.
import { computed, onBeforeUnmount, onMounted, ref } from 'vue'
import { api, type Session } from '../lib/api'
import { has, app } from '../lib/session'
import { hosts as hosts_, listener, loopbackOnly, portOf, wsUrl } from '../lib/reach'
import { kinds, type Target } from '../lib/snippets'
import Icon from '../components/Icon.vue'

const pick = ref(kinds[0].id)
const name = ref('my-thing')
const via = ref('')
const copied = ref('')
const baseline = new Set<string>()
const arrived = ref<Session | null>(null)
const watching = ref(false)
let timer: number | undefined

const kind = computed(() => kinds.find((k) => k.id === pick.value) ?? kinds[0])

function setting(flag: string) {
  return app.host?.settings.find((s) => s.flag === flag)?.value
}

const ws = computed(() => listener('websocket'))
const local = computed(() => loopbackOnly())
const hosts = computed(() => hosts_())

const host = computed(() => via.value || hosts.value[0] || '127.0.0.1')

const target = computed<Target>(() => {
  const mqtt = listener('mqtt')
  const osc = listener('osc')
  return {
    url: wsUrl(host.value),
    host: host.value,
    name: name.value.trim() || 'my-thing',
    token: has('auth'),
    mqtt: mqtt ? { port: portOf(mqtt.address), namespace: setting('--mqtt-namespace') ?? '/mqtt' } : null,
    osc: osc ? { port: portOf(osc.address), namespace: setting('--osc-namespace') ?? '/osc' } : null,
  }
})

const blocked = computed(() => kind.value.needs?.(target.value) ?? null)

async function copy(text: string, what: string) {
  await navigator.clipboard.writeText(text)
  copied.value = what
  window.setTimeout(() => { if (copied.value === what) copied.value = '' }, 1600)
}

// Anything that connects after the page opened counts; one whose name
// matches what was typed is preferred.
async function look() {
  const sessions = await api.get<Session[]>('/sessions').catch(() => [] as Session[])
  const fresh = sessions.filter((s) => !s.internal && !baseline.has(s.id))
  const wanted = target.value.name.toLowerCase()
  arrived.value = fresh.find((s) => s.name.toLowerCase().includes(wanted)) ?? fresh[0] ?? arrived.value
}

onMounted(async () => {
  const sessions = await api.get<Session[]>('/sessions').catch(() => [] as Session[])
  for (const s of sessions) baseline.add(s.id)
  watching.value = true
  timer = window.setInterval(look, 1500)
})
onBeforeUnmount(() => window.clearInterval(timer))

function again() {
  if (arrived.value) baseline.add(arrived.value.id)
  arrived.value = null
}
</script>

<template>
  <div class="page">
    <div class="page-head">
      <div class="intro">
        <h1 class="h" style="font-size: 30px">Connect something</h1>
        <span>Pick what you have. You get the exact lines to paste, with this relay's address already in them, and this page tells you the moment it shows up.</span>
      </div>
    </div>

    <div v-if="!ws" class="banner warn">
      <Icon name="alert" />
      <span>WebSocket is off on this host, so SDKs and the CLI cannot connect. Turn it on to use the lines below.</span>
    </div>
    <div v-else-if="local" class="banner info">
      <Icon name="alert" />
      <span><strong>Only this machine can connect.</strong> The relay listens on {{ ws.address }}. To reach it from other devices, start it with <code>--host 0.0.0.0</code>{{ has('auth') ? '' : ' and turn on sign-in first' }}.</span>
    </div>
    <div v-else-if="!has('auth')" class="banner warn">
      <Icon name="alert" />
      <span><strong>No sign-in yet.</strong> Anyone who can reach {{ ws.address }} may read and write everything. Fine on a bench; turn on sign-in (<code>--auth-port</code>) before it leaves the room.</span>
    </div>

    <section class="card stack" style="gap: 14px">
      <span class="lbl">What do you have?</span>
      <div class="kinds" role="radiogroup" aria-label="What you are connecting">
        <button
          v-for="k in kinds"
          :key="k.id"
          class="kind"
          role="radio"
          :aria-checked="pick === k.id"
          @click="pick = k.id"
        >
          <strong>{{ k.title }}</strong>
          <span class="dim">{{ k.via }}</span>
        </button>
      </div>
      <span class="dim" style="font-size: 13px">SDKs and the CLI speak CLASP directly. OSC and MQTT gear uses a door on the relay. MIDI, DMX and Art-Net need a small bridge next to the hardware.</span>
    </section>

    <section class="grid two">
      <div class="card stack" style="gap: 14px">
        <span class="lbl">First, who is it</span>
        <label class="field">
          <span class="lbl">Name it shows as</span>
          <input v-model="name" class="in" maxlength="64" />
        </label>
        <label v-if="hosts.length > 1" class="field">
          <span class="lbl">Reach this relay at</span>
          <select v-model="via" class="in">
            <option value="">{{ hosts[0] }}</option>
            <option v-for="h in hosts.slice(1)" :key="h" :value="h">{{ h }}</option>
          </select>
        </label>
        <p v-if="has('auth')" class="dim" style="margin: 0">
          This relay checks tokens. Put one in <code>CLASP_TOKEN</code>; it needs a scope covering where your thing writes, such as <code>write:/{{ target.name.toLowerCase().replace(/[^a-z0-9_-]+/g, '-') }}/**</code>.
        </p>
        <p v-else class="dim" style="margin: 0">Nothing to set up here: this relay is open, so the lines work as they are.</p>
      </div>

      <div class="card stack" style="gap: 12px">
        <div class="row" style="justify-content: space-between">
          <span class="lbl">Then, {{ kind.title }}</span>
          <button v-if="!blocked" class="btn sm" @click="copy((kind.install ? kind.install(target) + '\n\n' : '') + kind.code(target), 'code')">
            <Icon name="copy" />{{ copied === 'code' ? 'Copied' : 'Copy' }}
          </button>
        </div>
        <p v-if="blocked" class="banner warn" style="margin: 0">{{ blocked }}</p>
        <template v-else>
          <pre v-if="kind.install" class="code block">{{ kind.install(target) }}</pre>
          <pre class="code block">{{ kind.code(target) }}</pre>
          <span class="dim" style="font-size: 13px">Its value lands at <code>{{ kind.lands(target) }}</code>.</span>
        </template>
      </div>
    </section>

    <section class="card stack" aria-live="polite">
      <span class="lbl">Check, did it arrive</span>
      <template v-if="arrived">
        <div class="banner ok">
          <Icon name="check" />
          <span><strong>{{ arrived.name || arrived.id }}</strong> is connected over {{ arrived.transport ?? 'an unknown transport' }}{{ arrived.address ? ` from ${arrived.address}` : '' }}.</span>
        </div>
        <div class="row">
          <RouterLink class="btn p" :to="`/tap`">Watch it in Signal tap</RouterLink>
          <RouterLink class="btn" :to="`/clients?id=${encodeURIComponent(arrived.id)}`">See it in Clients</RouterLink>
          <button class="btn" @click="again">Connect another</button>
        </div>
      </template>
      <p v-else class="dim" style="margin: 0">
        <span class="pulse" aria-hidden="true" /> Listening on every door for anything new. This flips by itself when it connects.
      </p>
      <details>
        <summary class="lbl" style="cursor: pointer">What happens when it connects</summary>
        <ul class="dim" style="margin: 10px 0 0; padding-left: 18px; display: grid; gap: 6px">
          <li>It sends HELLO with its name, features and token; the relay answers WELCOME with a session id and a snapshot of what it may read.</li>
          <li>It is refused when the token is unknown or has ended, when the relay is full, or when one address tries too many handshakes at once.</li>
          <li>If the connection drops, the SDKs reconnect by themselves, with a growing wait in between.</li>
        </ul>
      </details>
    </section>
  </div>
</template>

<style scoped>
.kinds { display: grid; grid-template-columns: repeat(auto-fill, minmax(190px, 1fr)); gap: 10px; }
.kind {
  display: flex; flex-direction: column; align-items: flex-start; gap: 4px; text-align: left;
  padding: 12px 14px; border: 1.5px solid var(--line); background: var(--paper); color: var(--ink);
  font: 500 14px Archivo, sans-serif; cursor: pointer; min-height: 64px;
}
.kind span { font-size: 12px; }
.kind:hover { background: var(--warm); }
.kind[aria-checked='true'] { background: var(--ink); color: var(--paper); box-shadow: 3px 3px 0 var(--teal); }
.kind[aria-checked='true'] .dim { color: var(--hair); }
.two { grid-template-columns: repeat(auto-fit, minmax(min(380px, 100%), 1fr)); align-items: start; }
pre.block { margin: 0; padding: 12px; white-space: pre-wrap; word-break: break-word; line-height: 1.5; }
.pulse { display: inline-block; width: 9px; height: 9px; background: var(--teal); margin-right: 6px; animation: pulse 1.2s steps(2) infinite; }
@keyframes pulse { 50% { opacity: .2; } }
@media (prefers-reduced-motion: reduce) { .pulse { animation: none; } }
</style>
