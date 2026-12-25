<script setup lang="ts">
// The Studio: run it here, or join one somewhere else. Only what the
// bundled router supports is offered, so a save never fails on a flag.
import { computed, onMounted, ref } from 'vue'
import { CODE_PREFIX, asStudioCode, savedCode, studioCode } from '../../lib/studio-code'
import type { Router } from '../../lib/types'
import { useRouters } from '../../composables/useRouters'
import { useStudio } from '../../composables/useStudio'
import { useNotifications } from '../../composables/useNotifications'
import Sheet from './Sheet.vue'
import StudioMore from './StudioMore.vue'
import { useNetwork } from '../../composables/useNetwork'
import { useRules } from '../../composables/useRules'
import { useAppConfig } from '../../composables/useAppConfig'
import { useElectron } from '../../composables/useElectron'

const emit = defineEmits<{ close: [] }>()

const { routers, add, edit, remove } = useRouters()
const { studio, studioState, studioUrl, moveTo } = useStudio()
const { notify } = useNotifications()

const current = computed(() => studio.value)
const where = ref<'here' | 'join'>(current.value?.isRemote ? 'join' : 'here')

function split(address?: string) {
  const a = address || 'localhost:7330'
  const i = a.lastIndexOf(':')
  return { host: i > 0 ? a.slice(0, i) : a, port: Number(i > 0 ? a.slice(i + 1) : 7330) || 7330 }
}

const here = split(current.value && !current.value.isRemote ? current.value.address : undefined)
// A name for each tab: the Studio here keeps its own, and one joined is
// called what it is called there, or by its address.
const hereName = ref(current.value && !current.value.isRemote ? current.value.name : 'My Studio')
const joinName = ref(current.value?.isRemote ? current.value.name : '')
const name = computed({
  get: () => (where.value === 'here' ? hereName.value : joinName.value),
  set: (v: string) => { if (where.value === 'here') hereName.value = v; else joinName.value = v },
})
const port = ref(here.port)
const open = ref(here.host === '0.0.0.0')
const announce = ref(!!current.value?.announce)
// A Studio from before 5.1 kept its code in a token file.
const hereCode = current.value && !current.value.isRemote ? savedCode(current.value) : ''
const useCode = ref(!!hereCode && current.value?.authEnabled !== false)
const code = ref(hereCode)
// Masked until asked: the code is a password, and screens get shared.
const showCode = ref(false)
const copied = ref(false)
async function copyCode() {
  await navigator.clipboard.writeText(asStudioCode(code.value)).catch(() => {})
  copied.value = true
  setTimeout(() => { copied.value = false }, 1500)
}
const url = ref(current.value?.isRemote ? current.value.address : 'wss://relay.clasp.to')
const joinCode = ref(current.value?.isRemote ? current.value.token ?? '' : '')
const busy = ref(false)

// The further settings (StudioMore), kept apart until saved.
const MORE_KEYS: (keyof Router)[] = [
  'useRules', 'useAppConfig', 'allowSignups', 'allowGuests', 'authPort',
  'mqttBridgeEnabled', 'mqttBridgePort', 'mqttBridgeNamespace', 'oscBridgeEnabled', 'oscBridgePort', 'oscBridgeNamespace',
  'noTtl', 'paramTtl', 'signalTtl', 'persistEnabled', 'journalEnabled', 'journalBackend', 'defraUrl',
  'rateLimit', 'maxSessions', 'quicEnabled', 'quicPort', 'certPath', 'keyPath', 'corsOrigin',
  'consoleEnabled', 'consolePort', 'federationEnabled', 'federationHub', 'federationId', 'federationToken',
  'healthEnabled', 'healthPort', 'metricsEnabled', 'metricsPort',
]
const more = ref<Partial<Router>>(
  Object.fromEntries(MORE_KEYS.filter((k) => current.value && !current.value.isRemote && current.value[k] !== undefined).map((k) => [k, current.value![k]]))
)
const engine = ref<'relay' | 'router'>('relay')
const consoleSetup = ref<string | null>(null)
const { lan } = useNetwork()
const { enabledCount } = useRules()
const { hasRules } = useAppConfig()
const joinAt = computed(() => (open.value ? lan.value.map((h) => `ws://${h}:${port.value}`) : []))

onMounted(async () => {
  const { invoke } = useElectron()
  const info = await invoke<{ engine: 'relay' | 'router'; consoleSetup: string | null }>('getStudioEngine', current.value?.id).catch(() => null)
  if (info) {
    engine.value = info.engine
    consoleSetup.value = info.consoleSetup
  }
})

function randomCode() {
  code.value = studioCode()
}

async function save() {
  busy.value = true
  const old = current.value
  let ok: boolean
  if (where.value === 'here') {
    if (useCode.value && code.value.trim().replace(CODE_PREFIX, '').length < 12) {
      notify('Use a code of 12 characters or more, or let the Bridge make one.', 'error')
      busy.value = false
      return
    }
    if (more.value.useAppConfig && !useCode.value) {
      // Apps sign in, so the guard is on for the Bridge's devices too.
      useCode.value = true
      if (!code.value) randomCode()
      notify('Running access settings needs a code, so the Studio now asks for one.', 'info')
    }
    const config: Partial<Router> = {
      name: name.value.trim() || 'My Studio',
      address: `${open.value ? '0.0.0.0' : 'localhost'}:${port.value}`,
      announce: announce.value,
      authEnabled: useCode.value,
      token: useCode.value ? asStudioCode(code.value) : undefined,
      isRemote: false,
      ...more.value,
    }
    if (old && !old.isRemote) {
      edit(old.id)
      ok = await add({ ...old, ...config, id: old.id, error: undefined })
    } else {
      // Back to a Studio here: reuse the router from before if there is one.
      const local = (routers.value as Router[]).find((r) => !r.isRemote)
      const id = local?.id ?? `local-${Date.now()}`
      if (local) edit(local.id)
      ok = await add({ ...(local ?? {}), ...config, id, error: undefined })
      if (ok) await moveTo(id)
    }
  } else {
    const at = url.value.trim()
    if (!/^wss?:\/\/./.test(at)) {
      notify('A Studio address starts with ws:// or wss://', 'error')
      busy.value = false
      return
    }
    const existing = old?.isRemote ? old : undefined
    if (existing) edit(existing.id)
    const id = existing?.id ?? `remote-${Date.now()}`
    ok = await add({
      ...(existing ?? {}),
      id,
      name: name.value.trim() || at.replace(/^wss?:\/\//, ''),
      address: at,
      isRemote: true,
      remoteAddress: undefined,
      token: joinCode.value.trim() || undefined,
      error: undefined,
    })
    if (ok && !existing) await moveTo(id)
    // A join that failed leaves nothing behind: the Studio stays as it was,
    // and the sheet stays open to fix the address or the code.
    if (!ok && !existing) await remove(id)
  }
  busy.value = false
  if (ok) {
    notify(where.value === 'here' ? 'The Studio is running' : 'Joined the Studio', 'success')
    emit('close')
  }
}

async function stopOthers() {
  // Their devices move to this Studio first, so none is left on a router
  // that is gone.
  if (current.value) await moveTo(current.value.id)
  for (const r of (routers.value as Router[]).filter((r) => r.id !== current.value?.id)) await remove(r.id)
}

const others = computed(() => (routers.value as Router[]).filter((r) => r.id !== current.value?.id))

async function copyUrl() {
  await navigator.clipboard.writeText(studioUrl.value).catch(() => {})
  notify('Copied the Studio address', 'success')
}
</script>

<template>
  <Sheet title="Studio" subtitle="Every input and output meets here. Apps with a CLASP library can join it too." @close="emit('close')">
    <div v-if="current" class="now">
      <span class="pb-dot" :class="studioState.cls" />
      <div>
        <b>{{ current.name }}</b>
        <span v-if="current.error" class="why">{{ current.error }}</span>
        <span v-else>{{ studioState.text }} at {{ studioUrl }}</span>
      </div>
      <button v-if="!current.error" class="pb-btn small" :disabled="!studioUrl" @click="copyUrl">Copy address</button>
    </div>

    <div class="pb-seg where" role="tablist">
      <button role="tab" :aria-selected="where === 'here'" :class="{ on: where === 'here' }" @click="where = 'here'">Run it on this computer</button>
      <button role="tab" :aria-selected="where === 'join'" :class="{ on: where === 'join' }" @click="where = 'join'">Join one elsewhere</button>
    </div>

    <form id="studio-form" class="form" @submit.prevent="save">
      <label class="pb-label" for="studio-name">Name</label>
      <input id="studio-name" v-model="name" class="pb-input prose" :placeholder="where === 'join' ? (url.replace(/^wss?:\/\//, '') || 'The name it goes by') : 'My Studio'" />

      <template v-if="where === 'here'">
        <div class="row">
          <label class="pb-label" for="studio-port">Port</label>
          <input id="studio-port" v-model.number="port" class="pb-input" type="number" min="1024" max="65535" />
        </div>
        <div class="opt">
          <div>
            <b>Let other computers join</b>
            <small>{{ open ? 'Anyone on this network can reach it.' : 'Only apps on this computer can reach it.' }}</small>
          </div>
          <button type="button" class="pb-switch" role="switch" :aria-checked="open" aria-label="Let other computers join" @click="open = !open" />
        </div>
        <div v-if="open" class="opt">
          <div>
            <b>Show it on the network</b>
            <small>Other Bridges and apps find it without typing an address.</small>
          </div>
          <button type="button" class="pb-switch" role="switch" :aria-checked="announce" aria-label="Show it on the network" @click="announce = !announce" />
        </div>
        <div class="opt">
          <div>
            <b>Ask for a code</b>
            <small>Apps must send this code to join. {{ open && !useCode ? 'Recommended when others can reach it.' : '' }}</small>
          </div>
          <button type="button" class="pb-switch" role="switch" :aria-checked="useCode" aria-label="Ask for a code" @click="useCode = !useCode; if (useCode && !code) randomCode()" />
        </div>
        <div v-if="useCode" class="code">
          <input v-model="code" class="pb-input" :type="showCode ? 'text' : 'password'" spellcheck="false" autocomplete="off" aria-label="Code" />
          <button type="button" class="pb-btn small quiet" :aria-pressed="showCode" @click="showCode = !showCode">{{ showCode ? 'Hide' : 'Show' }}</button>
          <button type="button" class="pb-btn small quiet" @click="copyCode">{{ copied ? 'Copied' : 'Copy' }}</button>
          <button type="button" class="pb-btn small" @click="randomCode">New code</button>
        </div>
        <p v-if="joinAt.length" class="pb-hint">Other computers join at <code v-for="u in joinAt" :key="u">{{ u }}</code></p>
        <StudioMore
          v-model="more"
          :engine="engine"
          :rules="enabledCount"
          :access="hasRules()"
          :console-setup="consoleSetup"
          :port="port"
          :open="open"
          @close="emit('close')"
        />
      </template>

      <template v-else>
        <label class="pb-label" for="studio-url">Address</label>
        <input id="studio-url" v-model="url" class="pb-input" placeholder="wss://relay.clasp.to" spellcheck="false" />
        <p v-if="/relay\.clasp\.to/i.test(url)" class="pb-hint">The public relay is open to everyone: pick address names nobody else would.</p>
        <label class="pb-label" for="studio-code">Code <small>only if it asks for one</small></label>
        <input id="studio-code" v-model="joinCode" class="pb-input" type="password" autocomplete="off" />
      </template>
    </form>

    <p v-if="others.length" class="others">
      {{ others.length }} more {{ others.length === 1 ? 'router is' : 'routers are' }} set up from before.
      <button class="link" @click="stopOthers">Stop and remove {{ others.length === 1 ? 'it' : 'them' }}</button>
    </p>

    <template #footer>
      <button type="button" class="pb-btn" @click="emit('close')">Cancel</button>
      <button type="submit" form="studio-form" class="pb-btn primary" :disabled="busy">
        {{ busy ? 'Starting' : where === 'here' ? (current && !current.isRemote ? 'Save and restart' : 'Start it') : 'Join' }}
      </button>
    </template>
  </Sheet>
</template>

<style scoped>
.now { display: flex; align-items: center; gap: var(--sp3); padding: var(--sp3); margin-bottom: var(--sp4); border: 1.5px solid var(--rule); border-radius: var(--r-card); background: var(--leaf); }
.now > div { flex: 1; display: flex; flex-direction: column; }
.now b { font: 600 15px/1.2 var(--font-display); }
.now span { color: var(--graphite); font: 500 13px/1.3 var(--font-code); }
.now span.why { color: var(--ember); font: 500 14px/1.4 var(--font-body); }
.where { width: 100%; margin-bottom: var(--sp4); }
.where button { flex: 1; }
.form { display: flex; flex-direction: column; gap: var(--sp2); }
.row { margin-top: var(--sp2); }
.opt { display: flex; align-items: center; justify-content: space-between; gap: var(--sp3); padding: var(--sp3) 0; border-bottom: 1.5px solid var(--seam); }
.opt b { font: 700 14px/1.3 var(--font-body); display: block; }
.opt small, .pb-label small { color: var(--pencil); font: 500 12px/1.3 var(--font-body); }
.code { display: flex; gap: var(--sp2); margin-top: var(--sp2); }
.others { margin-top: var(--sp4); color: var(--graphite); font: 500 13px/1.4 var(--font-body); }
.pb-hint code { margin-left: 6px; font: 600 12px/1.4 var(--font-code); color: var(--ink); user-select: all; }
.link { border: 0; background: none; color: var(--verdigris); font: 700 13px/1 var(--font-body); cursor: pointer; text-decoration: underline; }
</style>
