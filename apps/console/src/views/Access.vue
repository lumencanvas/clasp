<script setup lang="ts">
// Who may connect and what each client may touch: keys made here, the
// other kinds of token this relay accepts, and its sign-in settings.
import { computed, reactive, ref, watch } from 'vue'
import Confirm from '../components/Confirm.vue'
import Icon from '../components/Icon.vue'
import { api } from '../lib/api'
import { ago, count, date } from '../lib/format'
import { usePoll } from '../lib/poll'
import { allows, app, can, has, home, myNamespaces } from '../lib/session'

interface Key {
  id: string
  label: string
  scopes: string[]
  created_at: number
  created_by: string
  expires_at: number | null
  revoked_at: number | null
  revoked_by: string | null
  live: boolean
}

const { data, error, reload } = usePoll(() => api.get<{ available: boolean; keys: Key[] }>('/keys'), 10000)

const label = ref('')
const rows = reactive([{ action: 'write', pattern: myNamespaces().length ? home() : '' }])
const days = ref<string>('90')
const made = ref<{ token: string; key: Key } | null>(null)
const mintError = ref('')
const copied = ref(false)
const note = ref('')
const failed = ref('')

// How many values each scope's pattern covers today, looked up as typed.
const covers = ref<Record<number, number | null>>({})
let timer: number | undefined
let looked = 0
watch(
  () => rows.map((r) => r.pattern),
  () => {
    window.clearTimeout(timer)
    timer = window.setTimeout(async () => {
      const mine = ++looked
      const next: Record<number, number | null> = {}
      await Promise.all(
        rows.map(async (r, i) => {
          const p = r.pattern.trim()
          if (!p.startsWith('/')) return (next[i] = null)
          try {
            next[i] = (await api.get<{ total: number }>(`/params?pattern=${encodeURIComponent(p)}&limit=1`)).total
          } catch {
            next[i] = null
          }
        }),
      )
      if (mine === looked) covers.value = next
    }, 300)
  },
  { immediate: true },
)

const scopes = computed(() => rows.filter((r) => r.pattern.trim()).map((r) => `${r.action}:${r.pattern.trim()}`))

async function mint() {
  mintError.value = ''
  made.value = null
  copied.value = false
  try {
    made.value = await api.post<{ token: string; key: Key }>('/keys', {
      label: label.value,
      scopes: scopes.value,
      expires_days: days.value === 'never' ? null : Number(days.value),
    })
    label.value = ''
    await reload()
  } catch (e) {
    mintError.value = (e as Error).message
  }
}

async function copy() {
  if (!made.value) return
  await navigator.clipboard.writeText(made.value.token)
  copied.value = true
}

async function revoke(k: Key) {
  note.value = ''
  failed.value = ''
  try {
    const r = await api.post<{ closed: number }>(`/keys/${k.id}/revoke`, {})
    note.value = `${k.label} no longer works.${r.closed ? ` ${r.closed} connection${r.closed > 1 ? 's' : ''} using it ${r.closed > 1 ? 'were' : 'was'} closed.` : ''}`
  } catch (e) {
    failed.value = (e as Error).message
  }
  await reload()
}

async function forget(k: Key) {
  note.value = ''
  failed.value = ''
  try {
    await api.del(`/keys/${k.id}`)
  } catch (e) {
    failed.value = (e as Error).message
  }
  await reload()
}

function state(k: Key) {
  if (k.revoked_at) return { cls: 'bad', text: 'Revoked' }
  if (!k.live) return { cls: 'warn', text: 'Expired' }
  return { cls: 'ok', text: 'Works' }
}

const kinds = computed(() => [
  { on: data.value?.available ?? false, name: 'Keys made here', how: 'Made on this page for a client or device, shown once, revoked here.' },
  { on: has('auth'), name: 'Sign-in tokens', how: 'Issued by the sign-in endpoints (/auth/login, /auth/guest) on the auth port.' },
  { on: has('signing_key'), name: 'Signed tokens', how: 'Issued with the signing key, accepted by every relay holding its verifying key.' },
  { on: has('caps'), name: 'Capability tokens', how: 'Delegated tokens checked against the trust anchors.' },
  { on: has('registry'), name: 'Devices', how: 'Entities in the registry, each with its own key.' },
])

const signIn = computed(() => (app.host?.settings ?? []).filter((s) => s.section === 'Access'))
</script>

<template>
  <div class="page">
    <div class="page-head">
      <div class="intro">
        <h1 class="h" style="font-size: 34px">Access</h1>
        <span>Who may connect, and what each client may touch.</span>
      </div>
    </div>

    <div v-if="!has('auth')" class="banner warn">
      <Icon name="alert" />
      <div class="stack" style="gap: 4px">
        <b>Sign-in is off.</b>
        <span>Any client that reaches this relay may read and write everything, and no key is checked. Start it with <code>--auth-port 7350</code> to require a token; then keys made here work at once.</span>
        <RouterLink to="/settings?flag=--auth-port">See the setting</RouterLink>
      </div>
    </div>

    <p v-if="error" class="banner bad" role="alert">{{ error }}</p>
    <p v-if="failed" class="banner bad" role="alert">{{ failed }}</p>
    <p v-if="note" class="banner ok" role="status">{{ note }}</p>

    <div v-if="made" class="card stack" style="gap: 10px; box-shadow: 4px 4px 0 var(--sh)">
      <span class="lbl">Key for {{ made.key.label }}</span>
      <b>Copy it now. It is not shown again.</b>
      <div class="row" style="gap: 8px">
        <code class="m" style="word-break: break-all; flex: 1 1 320px; padding: 8px; background: var(--warm); border: 1.5px solid var(--line)">{{ made.token }}</code>
        <button class="btn p" type="button" @click="copy"><Icon name="copy" />{{ copied ? 'Copied' : 'Copy' }}</button>
      </div>
      <span class="dim" style="font-size: 13px">Give it to the client as its token: <code>CLASP_TOKEN</code> for the SDKs and the CLI, the password field for MQTT. It may {{ made.key.scopes.join(', ') }}{{ made.key.expires_at ? `, until ${date(made.key.expires_at)}` : '' }}.</span>
      <div class="row" style="gap: 8px">
        <RouterLink class="btn" to="/connect">Lines to paste</RouterLink>
        <button class="btn" type="button" @click="made = null">Done</button>
      </div>
    </div>

    <div class="cols">
      <form v-if="allows('mint') && data?.available" class="card stack" style="gap: 10px" @submit.prevent="mint">
        <span class="lbl">Make a key</span>
        <label class="field">
          <span class="lbl">For</span>
          <input v-model="label" class="in" maxlength="80" placeholder="Lighting desk" required />
        </label>
        <div class="stack" style="gap: 6px">
          <span class="lbl">May</span>
          <div v-for="(r, i) in rows" :key="i" class="row" style="gap: 6px; flex-wrap: nowrap">
            <select v-model="r.action" class="in" style="width: auto" :aria-label="`Scope ${i + 1} action`">
              <option value="read">read</option>
              <option value="write">write</option>
              <option v-if="can('admin')" value="admin">admin</option>
            </select>
            <input v-model="r.pattern" class="in m" style="flex: 1; min-width: 0" placeholder="/lights/**" spellcheck="false" :aria-label="`Scope ${i + 1} pattern`" />
            <span class="dim m" style="font-size: 12px; white-space: nowrap; width: 90px">{{ covers[i] == null ? '' : `${count(covers[i]!)} now` }}</span>
            <button v-if="rows.length > 1" type="button" class="btn sm" :aria-label="`Remove scope ${i + 1}`" @click="rows.splice(i, 1)">x</button>
          </div>
          <button type="button" class="btn sm" style="align-self: flex-start" @click="rows.push({ action: 'read', pattern: '' })">Add a scope</button>
          <span class="dim" style="font-size: 12px">Write includes read. <code>*</code> matches one level, <code>**</code> any depth. The number is how many values exist there today.</span>
          <span v-if="myNamespaces().length" class="dim" style="font-size: 12px">You make keys that read or write inside {{ myNamespaces().join(', ') }}.</span>
        </div>
        <label class="field">
          <span class="lbl">Works for</span>
          <select v-model="days" class="in" style="width: auto">
            <option value="7">7 days</option>
            <option value="30">30 days</option>
            <option value="90">90 days</option>
            <option value="365">a year</option>
            <option value="never">until revoked</option>
          </select>
        </label>
        <p v-if="mintError" class="error" role="alert" style="margin: 0">{{ mintError }}</p>
        <button class="btn p" type="submit" :disabled="!scopes.length">Make the key</button>
      </form>

      <section class="card stack" style="gap: 8px">
        <span class="lbl">Tokens this relay accepts</span>
        <div v-for="k in kinds" :key="k.name" class="row" style="gap: 10px; align-items: flex-start; padding: 6px 0; border-top: 1px solid var(--hair)">
          <span class="pill" :class="k.on ? 'ok' : 'teal'" style="width: 44px; text-align: center">{{ k.on ? 'On' : 'Off' }}</span>
          <div class="stack" style="gap: 2px; flex: 1">
            <b>{{ k.name }}</b>
            <span class="dim" style="font-size: 13px">{{ k.how }}</span>
          </div>
        </div>
        <span class="dim" style="font-size: 12px">To ask whether one client may do something, use <RouterLink to="/tap">Check as a client</RouterLink> on the Signal tap.</span>
      </section>
    </div>

    <section v-if="data?.available" class="card scroll" style="padding: 0">
      <div class="row" style="padding: 14px 16px 6px; justify-content: space-between">
        <span class="lbl">Keys made here</span>
        <span class="dim" style="font-size: 12px">Only the key's fingerprint is stored, so a lost key cannot be shown again: make a new one.</span>
      </div>
      <table class="t" style="min-width: 760px">
        <thead><tr><th scope="col">For</th><th scope="col">May</th><th scope="col">Made</th><th scope="col">Ends</th><th scope="col">State</th><th scope="col" /></tr></thead>
        <tbody>
          <tr v-for="k in data.keys" :key="k.id">
            <td><b>{{ k.label }}</b><div class="m dim" style="font-size: 11px">{{ k.id }}</div></td>
            <td><span v-for="s in k.scopes" :key="s" class="pill teal" style="margin: 0 4px 4px 0">{{ s }}</span></td>
            <td class="m dim" style="font-size: 12px">{{ ago(k.created_at * 1000) }} by {{ k.created_by }}</td>
            <td class="m dim" style="font-size: 12px">{{ k.revoked_at ? `revoked by ${k.revoked_by}` : k.expires_at ? date(k.expires_at) : 'never' }}</td>
            <td><span class="pill" :class="state(k).cls">{{ state(k).text }}</span></td>
            <td style="text-align: right">
              <Confirm v-if="k.live && allows('revoke')" label="Revoke" confirm="Revoke now" danger @yes="revoke(k)" />
              <button v-else-if="allows('revoke')" class="btn sm" type="button" @click="forget(k)">Forget</button>
            </td>
          </tr>
        </tbody>
      </table>
      <div v-if="!data.keys.length" class="empty">No keys yet.</div>
    </section>

    <section v-if="signIn.length" class="card stack" style="gap: 0">
      <span class="lbl" style="padding-bottom: 6px">Sign-in settings</span>
      <div v-for="s in signIn" :key="s.flag" class="row" style="justify-content: space-between; padding: 8px 0; border-top: 1px solid var(--hair)">
        <span>{{ s.label }}<span v-if="app.advanced" class="m dim" style="font-size: 11px; margin-left: 8px">{{ s.flag }}</span></span>
        <span class="m">{{ s.value }}</span>
      </div>
      <span class="dim" style="font-size: 12px; padding-top: 8px">These are set when the relay starts. <RouterLink to="/settings">All settings</RouterLink></span>
    </section>
  </div>
</template>

<style scoped>
.cols { display: grid; grid-template-columns: repeat(auto-fit, minmax(340px, 1fr)); gap: 16px; align-items: start; }
</style>
