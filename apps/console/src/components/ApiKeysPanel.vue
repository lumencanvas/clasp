<script setup lang="ts">
// Keys for scripts that call this console's API (clasp_ck_), on People:
// made with a role and a life, shown once, listed with their last use,
// revoked here. Not the keys clients connect to the relay with (Access).
import { computed, ref } from 'vue'
import { api, type Role } from '../lib/api'
import { ago, date } from '../lib/format'
import { usePoll } from '../lib/poll'
import Confirm from './Confirm.vue'
import Icon from './Icon.vue'

interface ApiKey {
  id: string
  label: string
  role: Role
  created_at: number
  created_by: string
  expires_at?: number
  last_used_at?: number
  last_used_from?: string
}

const LIVES = [
  { days: 30, label: '30 days' },
  { days: 90, label: '90 days' },
  { days: 365, label: 'A year' },
  { days: 0, label: 'Until revoked' },
]

const emit = defineEmits<{ changed: [] }>()
const { data, error, reload } = usePoll(() => api.get<ApiKey[]>('/api-keys'), 15000)

const label = ref('')
const role = ref<Role>('viewer')
const days = ref(90)
const made = ref<{ token: string; key: ApiKey } | null>(null)
const copied = ref(false)
const failed = ref('')
const note = ref('')

const origin = window.location.origin
const now = () => Math.floor(Date.now() / 1000)
const writes = computed(() => made.value && made.value.key.role !== 'viewer')

async function mint() {
  failed.value = ''
  note.value = ''
  made.value = null
  copied.value = false
  try {
    made.value = await api.post<{ token: string; key: ApiKey }>('/api-keys', {
      label: label.value.trim(),
      role: role.value,
      days: days.value || null,
    })
    label.value = ''
    await reload()
    emit('changed')
  } catch (e) {
    failed.value = (e as Error).message
  }
}

async function copy() {
  if (!made.value) return
  await navigator.clipboard.writeText(made.value.token)
  copied.value = true
}

async function revoke(k: ApiKey) {
  failed.value = ''
  note.value = ''
  try {
    await api.del(`/api-keys/${k.id}`)
    note.value = `${k.label} no longer works.`
    await reload()
    emit('changed')
  } catch (e) {
    failed.value = (e as Error).message
  }
}
</script>

<template>
  <section class="card stack" style="gap: 12px">
    <div class="stack" style="gap: 4px">
      <span class="lbl">Keys for scripts</span>
      <span class="dim" style="font-size: 13px">
        A script calls this console's API with a key, as a person with the key's role would, sending
        <code>Authorization: Bearer</code> and the key. A key never manages people or keys. Removing the person who made one revokes it.
        Keys for clients and devices are on <RouterLink to="/access">Access</RouterLink>.
      </span>
    </div>

    <p v-if="error" class="banner bad" role="alert">{{ error }}</p>
    <p v-if="failed" class="banner bad" role="alert">{{ failed }}</p>
    <p v-if="note" class="banner ok" role="status">{{ note }}</p>

    <div v-if="made" class="stack" style="gap: 10px; border: 1.5px solid var(--line); padding: 14px; box-shadow: 4px 4px 0 var(--sh)">
      <span class="lbl">Key for {{ made.key.label }}</span>
      <b>Copy it now. It is not shown again.</b>
      <div class="row" style="gap: 8px">
        <code class="m" style="word-break: break-all; flex: 1 1 320px; padding: 8px; background: var(--warm); border: 1.5px solid var(--line)">{{ made.token }}</code>
        <button class="btn p" type="button" @click="copy"><Icon name="copy" />{{ copied ? 'Copied' : 'Copy' }}</button>
      </div>
      <span class="dim" style="font-size: 13px">Keep it where the script reads its secrets, such as <code>CLASP_CONSOLE_KEY</code>. Then, for example:</span>
      <pre class="m" style="margin: 0; padding: 10px; background: var(--warm); border: 1.5px solid var(--hair); font-size: 12px; white-space: pre-wrap; overflow-wrap: anywhere">curl -H "Authorization: Bearer $CLASP_CONSOLE_KEY" {{ origin }}/api/overview<template v-if="writes">

curl -H "Authorization: Bearer $CLASP_CONSOLE_KEY" \
  -H "content-type: application/json" \
  -d '{"address": "/show/scene", "value": 2}' \
  {{ origin }}/api/params</template></pre>
      <span class="dim" style="font-size: 13px">It acts as {{ made.key.role }}{{ made.key.expires_at ? ` until ${date(made.key.expires_at)}` : ' until revoked' }}. Every change it makes is in the audit log as {{ made.key.label }} (key {{ made.key.id }}).</span>
      <button class="btn" type="button" style="align-self: flex-start" @click="made = null">Done</button>
    </div>

    <form class="row" style="gap: 10px; flex-wrap: wrap; align-items: flex-end" @submit.prevent="mint">
      <label class="stack" style="gap: 4px; flex: 1 1 200px">
        <span class="lbl" style="font-size: 10px">What it is for</span>
        <input v-model="label" class="in" maxlength="80" required placeholder="nightly backup, show control" />
      </label>
      <label class="stack" style="gap: 4px">
        <span class="lbl" style="font-size: 10px">Acts as</span>
        <select v-model="role" class="in">
          <option value="viewer">viewer: reads, taps</option>
          <option value="operator">operator: also sets and disconnects</option>
          <option value="admin">admin: also settings and bridges</option>
        </select>
      </label>
      <label class="stack" style="gap: 4px">
        <span class="lbl" style="font-size: 10px">Works for</span>
        <select v-model.number="days" class="in">
          <option v-for="l in LIVES" :key="l.days" :value="l.days">{{ l.label }}</option>
        </select>
      </label>
      <button class="btn p" type="submit">Make a key</button>
    </form>

    <div class="scroll">
      <table v-if="data && data.length" class="t" style="min-width: 640px">
        <thead><tr><th scope="col">Key</th><th scope="col">Acts as</th><th scope="col">Made</th><th scope="col">Works until</th><th scope="col">Last used</th><th scope="col"><span class="sr">Revoke</span></th></tr></thead>
        <tbody>
          <tr v-for="k in data" :key="k.id">
            <td><span style="font-weight: 700">{{ k.label }}</span> <span class="m dim" style="font-size: 12px">{{ k.id }}</span></td>
            <td class="m" style="font-size: 12px">{{ k.role }}</td>
            <td class="dim" style="font-size: 13px">{{ date(k.created_at) }} by {{ k.created_by }}</td>
            <td class="dim" style="font-size: 13px">
              <template v-if="!k.expires_at">Until revoked</template>
              <template v-else>{{ date(k.expires_at) }}<span v-if="k.expires_at - now() < 7 * 86400" class="pill warn" style="margin-left: 6px">Soon</span></template>
            </td>
            <td class="dim" style="font-size: 13px">{{ k.last_used_at ? `${ago(k.last_used_at * 1000)} from ${k.last_used_from}` : 'Never' }}</td>
            <td style="text-align: right"><Confirm label="Revoke" confirm="Revoke now" danger small @yes="revoke(k)" /></td>
          </tr>
        </tbody>
      </table>
      <div v-else-if="data" class="empty">No keys for scripts yet.</div>
    </div>
  </section>
</template>
