<script setup lang="ts">
// The Studio's further settings, in sections that open on demand: doors
// for MQTT and OSC gear, rules and access, memory, limits, network, the
// console, a hub to join, health and metrics. They run on the relay engine.
import { computed } from 'vue'
import { useRouter } from 'vue-router'
import type { Router } from '../../lib/types'
import { useElectron } from '../../composables/useElectron'
import { useNetwork } from '../../composables/useNetwork'

const more = defineModel<Partial<Router>>({ required: true })
const props = defineProps<{ engine: 'relay' | 'router'; rules: number; access: boolean; consoleSetup: string | null; port: number; open: boolean }>()
const emit = defineEmits<{ close: [] }>()
const router = useRouter()

const off = computed(() => props.engine !== 'relay')
const forget = computed({
  get: () => (more.value.noTtl || (more.value.paramTtl === undefined && more.value.signalTtl === undefined) ? 'never' : more.value.paramTtl === 3600 ? 'hour' : 'custom'),
  set: (v: string) => {
    if (v === 'never') more.value = { ...more.value, noTtl: true, paramTtl: undefined, signalTtl: undefined }
    else if (v === 'hour') more.value = { ...more.value, noTtl: false, paramTtl: 3600, signalTtl: 3600 }
    else more.value = { ...more.value, noTtl: false, paramTtl: more.value.paramTtl ?? 600, signalTtl: more.value.signalTtl ?? 600 }
  },
})
const journal = computed({
  get: () => (!more.value.journalEnabled ? 'off' : more.value.journalBackend === 'defra' ? 'defra' : 'here'),
  set: (v: string) => {
    more.value = { ...more.value, journalEnabled: v !== 'off', journalBackend: v === 'defra' ? 'defra' : 'sqlite' }
  },
})

async function pick(key: 'certPath' | 'keyPath') {
  const { invoke } = useElectron()
  const r = await invoke<{ canceled: boolean; filePaths?: string[] }>('showOpenDialog', {
    title: key === 'certPath' ? 'The certificate (PEM)' : 'Its private key (PEM)',
    properties: ['openFile'],
  })
  if (!r?.canceled && r?.filePaths?.[0]) more.value = { ...more.value, [key]: r.filePaths[0] }
}

function go(path: string) {
  emit('close')
  router.push(path)
}

const consoleUrl = computed(() => `http://127.0.0.1:${more.value.consolePort ?? 7380}`)

// What to set on a board or tablet: the doors listen where the Studio does.
const { lan } = useNetwork()
const here = computed(() => lan.value[0] ?? "this computer's address")
const prefix = (p: string | undefined, fallback: string) => (p || fallback).replace(/\/+$/, '')
</script>

<template>
  <div class="more" :class="{ off }">
    <p v-if="off" class="pb-hint warnline">
      This Bridge was built without the relay engine, so only the settings above run. A packaged Bridge has it.
    </p>

    <details>
      <summary><b>Rules and access</b><small>{{ more.useRules ? 'rules on' : 'rules off' }}, {{ more.useAppConfig ? 'access on' : 'access off' }}</small></summary>
      <label class="line">
        <input v-model="more.useRules" type="checkbox" :disabled="off" />
        <span>Run the rules from the Rules page <small>({{ rules }} on)</small></span>
        <button type="button" class="pb-btn small quiet" @click="go('/pro/rules')">Edit rules</button>
      </label>
      <label class="line">
        <input v-model="more.useAppConfig" type="checkbox" :disabled="off" />
        <span>Run the access settings from the Access page <small>{{ access ? '' : '(none yet)' }}</small></span>
        <button type="button" class="pb-btn small quiet" @click="go('/pro/access')">Edit access</button>
      </label>
      <template v-if="more.useAppConfig">
        <label class="line sub"><input v-model="more.allowSignups" type="checkbox" :disabled="off" /><span>People can sign up</span></label>
        <label class="line sub"><input v-model="more.allowGuests" type="checkbox" :disabled="off" /><span>Apps can join as guests</span></label>
        <p class="pb-hint">Sign-in for apps runs on port {{ more.authPort ?? port + 20 }}.</p>
      </template>
    </details>

    <details>
      <summary><b>MQTT and OSC gear</b><small>let devices that speak these join the Studio directly</small></summary>
      <label class="line"><input v-model="more.mqttBridgeEnabled" type="checkbox" :disabled="off" /><span>Take MQTT clients, such as ESP32 boards</span></label>
      <div v-if="more.mqttBridgeEnabled" class="grid">
        <label class="pp-field"><span>Port</span><input v-model.number="more.mqttBridgePort" class="pb-input" type="number" placeholder="1883" /></label>
        <label class="pp-field"><span>Address prefix</span><input v-model="more.mqttBridgeNamespace" class="pb-input" placeholder="/mqtt" /></label>
      </div>
      <p v-if="more.mqttBridgeEnabled && open" class="pb-hint">
        On the board: server <code>{{ here }}</code>, port <code>{{ more.mqttBridgePort || 1883 }}</code>.
        A message on <code>home/temp</code> arrives as <code>{{ prefix(more.mqttBridgeNamespace, '/mqtt') }}/home/temp</code>.
      </p>
      <label class="line"><input v-model="more.oscBridgeEnabled" type="checkbox" :disabled="off" /><span>Take OSC from apps and tablets</span></label>
      <div v-if="more.oscBridgeEnabled" class="grid">
        <label class="pp-field"><span>Port</span><input v-model.number="more.oscBridgePort" class="pb-input" type="number" placeholder="8000" /></label>
        <label class="pp-field"><span>Address prefix</span><input v-model="more.oscBridgeNamespace" class="pb-input" placeholder="/osc" /></label>
      </div>
      <p v-if="more.oscBridgeEnabled && open" class="pb-hint">
        In the app: host <code>{{ here }}</code>, port <code>{{ more.oscBridgePort || 8000 }}</code>.
        <code>/1/fader1</code> arrives as <code>{{ prefix(more.oscBridgeNamespace, '/osc') }}/1/fader1</code>.
      </p>
      <p v-if="(more.oscBridgeEnabled || more.mqttBridgeEnabled) && !open" class="pb-hint shut">
        Only this computer can reach these until <b>Let other computers join</b> is on, above.
      </p>
      <p v-if="more.oscBridgeEnabled || more.mqttBridgeEnabled" class="pb-hint">OSC has no passwords, and MQTT gear is let in without one: anyone who can reach these ports can send.</p>
    </details>

    <details>
      <summary><b>Memory</b><small>what the Studio keeps</small></summary>
      <label class="pp-field">
        <span>Values not changed for a while</span>
        <select v-model="forget" class="pb-select" :disabled="off">
          <option value="never">stay until changed</option>
          <option value="hour">are forgotten after an hour</option>
          <option value="custom">are forgotten after...</option>
        </select>
      </label>
      <div v-if="forget === 'custom'" class="grid">
        <label class="pp-field"><span>Values, seconds</span><input v-model.number="more.paramTtl" class="pb-input" type="number" min="1" /></label>
        <label class="pp-field"><span>Signal names, seconds</span><input v-model.number="more.signalTtl" class="pb-input" type="number" min="1" /></label>
      </div>
      <label class="line"><input v-model="more.persistEnabled" type="checkbox" :disabled="off" /><span>Keep values when the Studio restarts</span></label>
      <label class="pp-field">
        <span>Journal of every change</span>
        <select v-model="journal" class="pb-select" :disabled="off">
          <option value="off">off</option>
          <option value="here">on this computer</option>
          <option value="defra">in DefraDB</option>
        </select>
      </label>
      <label v-if="journal === 'defra'" class="pp-field">
        <span>DefraDB node</span>
        <input v-model="more.defraUrl" class="pb-input" placeholder="http://localhost:9181" spellcheck="false" />
      </label>
    </details>

    <details>
      <summary><b>Limits</b><small>{{ more.rateLimit ? `${more.rateLimit} a second per app` : 'no rate limit' }}</small></summary>
      <div class="grid">
        <label class="pp-field"><span>Messages a second per app (0: no limit)</span><input v-model.number="more.rateLimit" class="pb-input" type="number" min="0" placeholder="0" :disabled="off" /></label>
        <label class="pp-field"><span>Apps at once</span><input v-model.number="more.maxSessions" class="pb-input" type="number" min="1" placeholder="no limit" /></label>
      </div>
    </details>

    <details>
      <summary><b>Network</b><small>QUIC, browser origins</small></summary>
      <label class="line"><input v-model="more.quicEnabled" type="checkbox" :disabled="off" /><span>Also take QUIC connections</span></label>
      <template v-if="more.quicEnabled">
        <div class="grid">
          <label class="pp-field"><span>QUIC port</span><input v-model.number="more.quicPort" class="pb-input" type="number" placeholder="7331" /></label>
        </div>
        <div class="files">
          <button type="button" class="pb-btn small" @click="pick('certPath')">{{ more.certPath ? 'Certificate: ' + more.certPath.split(/[\\/]/).pop() : 'Pick the certificate' }}</button>
          <button type="button" class="pb-btn small" @click="pick('keyPath')">{{ more.keyPath ? 'Key: ' + more.keyPath.split(/[\\/]/).pop() : 'Pick its key' }}</button>
        </div>
      </template>
      <label class="pp-field">
        <span>Web pages allowed to sign in (comma separated)</span>
        <input v-model="more.corsOrigin" class="pb-input" placeholder="https://show.example" spellcheck="false" :disabled="off" />
      </label>
    </details>

    <details>
      <summary><b>Console</b><small>the Studio's web admin, on this computer</small></summary>
      <label class="line"><input v-model="more.consoleEnabled" type="checkbox" :disabled="off" /><span>Run the CLASP Console</span></label>
      <template v-if="more.consoleEnabled">
        <div class="grid">
          <label class="pp-field"><span>Port</span><input v-model.number="more.consolePort" class="pb-input" type="number" placeholder="7380" /></label>
        </div>
        <p class="pb-hint">
          <a :href="consoleUrl" target="_blank" rel="noopener">Open {{ consoleUrl }}</a>
          <template v-if="consoleSetup"> · first time: <a :href="consoleSetup" target="_blank" rel="noopener">make the first admin</a> (the link lasts 30 minutes)</template>
        </p>
      </template>
    </details>

    <details>
      <summary><b>Join a hub</b><small>share state with a Studio elsewhere</small></summary>
      <label class="line"><input v-model="more.federationEnabled" type="checkbox" :disabled="off" /><span>Connect this Studio to a hub</span></label>
      <div v-if="more.federationEnabled" class="grid">
        <label class="pp-field"><span>Hub address</span><input v-model="more.federationHub" class="pb-input" placeholder="wss://hub.example:7330" spellcheck="false" /></label>
        <label class="pp-field"><span>This Studio's name there</span><input v-model="more.federationId" class="pb-input" placeholder="stage-left" /></label>
        <label class="pp-field"><span>Hub code</span><input v-model="more.federationToken" class="pb-input" type="password" autocomplete="off" /></label>
      </div>
    </details>

    <details>
      <summary><b>Health and metrics</b><small>for monitoring tools, on this computer</small></summary>
      <label class="line"><input v-model="more.healthEnabled" type="checkbox" :disabled="off" /><span>Health check (/healthz)</span></label>
      <label v-if="more.healthEnabled" class="pp-field"><span>Port</span><input v-model.number="more.healthPort" class="pb-input" type="number" placeholder="8080" /></label>
      <label class="line"><input v-model="more.metricsEnabled" type="checkbox" :disabled="off" /><span>Prometheus metrics (/metrics)</span></label>
      <label v-if="more.metricsEnabled" class="pp-field"><span>Port</span><input v-model.number="more.metricsPort" class="pb-input" type="number" placeholder="9090" /></label>
    </details>
  </div>
</template>

<style scoped>
.more { margin-top: var(--sp4); border-top: 1.5px solid var(--seam); }
.warnline { margin: var(--sp3) 0 0; color: var(--ember); }
.shut { color: var(--ember); }
details { border-bottom: 1.5px solid var(--seam); padding: var(--sp2) 0; }
summary { display: flex; align-items: baseline; gap: var(--sp3); padding: var(--sp2) 0; cursor: pointer; list-style: none; }
summary::-webkit-details-marker { display: none; }
summary::before { content: '+'; width: 14px; font: 700 15px/1 var(--font-code); color: var(--verdigris); }
details[open] summary::before { content: '-'; }
summary b { font: 700 14px/1.3 var(--font-body); color: var(--ink); }
summary small { flex: 1; text-align: right; font: 500 12px/1.3 var(--font-body); color: var(--pencil); }
details > *:not(summary) { margin: var(--sp2) 0 var(--sp2) 22px; }
.line { display: flex; align-items: center; gap: var(--sp2); font: 600 13px/1.35 var(--font-body); color: var(--ink); }
.line span { flex: 1; }
.line small { color: var(--pencil); font-weight: 500; }
.line input { accent-color: var(--verdigris); width: 16px; height: 16px; }
.line.sub { margin-left: 46px; }
.grid { display: grid; grid-template-columns: repeat(auto-fit, minmax(160px, 1fr)); gap: var(--sp2) var(--sp3); }
.files { display: flex; flex-wrap: wrap; gap: var(--sp2); }
.pb-hint a { color: var(--verdigris); font-weight: 700; }
.off details { opacity: .6; }
</style>
