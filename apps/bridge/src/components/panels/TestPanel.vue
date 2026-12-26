<script setup lang="ts">
// Send: put a value on the Studio, or straight out of one device, and see
// how everything is doing.
import { computed, ref } from 'vue'
import type { Connection, Router } from '../../lib/types'
import { useConnections } from '../../composables/useConnections'
import { useRouters } from '../../composables/useRouters'
import { useStudio } from '../../composables/useStudio'
import { useDiagnostics } from '../../composables/useDiagnostics'
import { useNotifications } from '../../composables/useNotifications'
import { problemOf } from '../../lib/device-help'
import { receives } from '../../lib/patch-model'

const { connections } = useConnections()
const { routers } = useRouters()
const { studio } = useStudio()
const { diagnosticsResult, runDiagnostics } = useDiagnostics()
const { notify } = useNotifications()

const address = ref('/demo/level')
const value = ref('0.5')
const deviceId = ref('')
const deviceAddress = ref('')
const deviceValue = ref('1')
const checking = ref(false)

const outputs = computed(() => (connections.value as Connection[]).filter(receives))
const device = computed(() => outputs.value.find((c) => c.id === deviceId.value) ?? outputs.value[0])
// The menu shows the device a send goes to, the first output until one is picked.
const picked = computed({ get: () => device.value?.id ?? '', set: (id: string) => { deviceId.value = id } })

/** A typed value as what it reads as: a number, true or false, else text. */
function typed(v: string): unknown {
  const t = v.trim()
  if (t === 'true' || t === 'false') return t === 'true'
  return t !== '' && Number.isFinite(Number(t)) ? Number(t) : v
}

async function toStudio() {
  if (!studio.value) return
  const r = await window.clasp?.routeSignal({ sourceId: studio.value.id, protocol: 'clasp', address: address.value.trim(), value: typed(value.value) })
  if (r?.success) notify(`Set ${address.value.trim()} to ${value.value} on the Studio`, 'success')
  else notify(`Not sent: ${r?.error ?? 'no Studio'}`, 'error')
}

async function toDevice() {
  const d = device.value
  if (!d) return
  const r = await window.clasp?.sendTestSignal({ bridgeId: d.id, protocol: d.type, signalAddress: deviceAddress.value.trim(), value: typed(deviceValue.value) })
  if (r?.success) notify(`Sent ${deviceValue.value} out of ${d.name}`, 'success')
  else notify(`Not sent: ${r?.error ?? 'unknown'}`, 'error')
}

function words(status?: string): { cls: string; text: string } {
  if (status === 'connected' || status === 'running') return { cls: 'live', text: 'Working' }
  if (status === 'starting' || status === 'reconnecting') return { cls: 'busy', text: 'Starting' }
  if (status === 'error') return { cls: 'bad', text: 'Not working' }
  return { cls: '', text: 'Stopped' }
}

async function check() {
  checking.value = true
  try {
    await runDiagnostics()
  } finally {
    checking.value = false
  }
}

const HINTS: Record<string, string> = {
  osc: '/1/fader1', midi: '/cc/1/7', artnet: '0/1 (universe/channel)', sacn: '1/1 (universe/channel)',
  dmx: '1 (channel)', mqtt: 'topic/name', websocket: '/any/address', http: '/name',
}
</script>

<template>
  <div class="pp">
    <header class="pp-head">
      <div>
        <h1>Send</h1>
        <p>Try things by hand: put a value on the Studio, where every device and app listening gets it, or send one straight out of a device to see the gear react.</p>
      </div>
    </header>

    <section class="pp-panel">
      <header><h2>To the Studio</h2><small>{{ studio?.name ?? 'no Studio' }}</small></header>
      <form class="line" @submit.prevent="toStudio">
        <label class="pp-field grow"><span>Address</span><input v-model="address" class="pb-input" spellcheck="false" /></label>
        <label class="pp-field"><span>Value</span><input v-model="value" class="pb-input" /></label>
        <button class="pb-btn primary" :disabled="!studio">Send</button>
      </form>
    </section>

    <section class="pp-panel">
      <header><h2>Straight out of a device</h2><small>skips the Studio</small></header>
      <p v-if="!outputs.length" class="pp-empty">No outputs yet. Add one on the patchbay.</p>
      <form v-else class="line" @submit.prevent="toDevice">
        <label class="pp-field">
          <span>Device</span>
          <select v-model="picked" class="pb-select">
            <option v-for="c in outputs" :key="c.id" :value="c.id">{{ c.name }}</option>
          </select>
        </label>
        <label class="pp-field grow"><span>Its address</span><input v-model="deviceAddress" class="pb-input" :placeholder="HINTS[device?.type ?? ''] ?? '/address'" spellcheck="false" /></label>
        <label class="pp-field"><span>Value</span><input v-model="deviceValue" class="pb-input" /></label>
        <button class="pb-btn primary">Send</button>
      </form>
    </section>

    <section class="pp-panel">
      <header>
        <h2>How everything is</h2>
        <button class="pb-btn small" :disabled="checking" @click="check">{{ checking ? 'Checking' : 'Check this computer' }}</button>
      </header>
      <div v-for="r in routers as Router[]" :key="r.id" class="pp-row health">
        <span class="dot" :class="words(r.status).cls" />
        <b>{{ r.name }}</b><small>Studio</small>
        <span class="what">{{ words(r.status).text }}{{ r.error ? `: ${r.error}` : '' }}</span>
      </div>
      <div v-for="c in connections as Connection[]" :key="c.id" class="pp-row health">
        <span class="dot" :class="words(c.status).cls" />
        <b>{{ c.name }}</b><small>{{ c.type }}</small>
        <span class="what">{{ words(c.status).text }}{{ c.status === 'error' && c.error ? `: ${problemOf(c.type, c.error).title}` : '' }}</span>
      </div>
      <div v-if="diagnosticsResult" class="pp-sub">
        <h3>This computer</h3>
        <p class="diag">
          Bridge service {{ diagnosticsResult.bridgeService.running ? `running (process ${diagnosticsResult.bridgeService.pid})` : 'not running' }} ·
          {{ diagnosticsResult.system.platform }} · Electron {{ diagnosticsResult.system.electronVersion }} ·
          app memory {{ Math.round(diagnosticsResult.system.memoryUsage.heapUsed / 1048576) }} MB
        </p>
        <div v-for="s in diagnosticsResult.servers" :key="s.name" class="pp-row diag">
          <b>{{ s.name }}</b><span class="what">{{ s.messagesIn }} in, {{ s.messagesOut }} out, {{ s.errors }} errors</span>
        </div>
      </div>
    </section>
  </div>
</template>

<style scoped>
.line { display: flex; flex-wrap: wrap; align-items: end; gap: var(--sp3); }
.line .grow { flex: 1; min-width: 220px; }
.line .pp-field:not(.grow) { width: 180px; }
.pp-panel > header .pb-btn { margin-left: auto; }
.health { gap: var(--sp3); }
.health b { font: 700 14px/1.3 var(--font-body); }
.health small { font: 500 12px/1 var(--font-code); color: var(--pencil); }
.health .what, .diag .what { flex: 1; text-align: right; font: 600 13px/1.3 var(--font-body); color: var(--graphite); }
.dot { width: 10px; height: 10px; border-radius: 50%; background: var(--pencil); flex: none; }
.dot.live { background: var(--verdigris); }
.dot.busy { background: var(--amber); }
.dot.bad { background: var(--ember); }
.diag { margin: 0 0 var(--sp2); font: 500 13px/1.5 var(--font-body); color: var(--graphite); }
</style>
