<script setup lang="ts">
import { ref } from 'vue'
import Confirm from '../components/Confirm.vue'
import PasswordField from '../components/PasswordField.vue'
import { api, type AuditEntry, type Person, type Role } from '../lib/api'
import { date } from '../lib/format'
import { usePoll } from '../lib/poll'

const ROLES: { role: Role; says: string }[] = [
  { role: 'viewer', says: 'Sees every page and the live tap. Changes nothing.' },
  { role: 'operator', says: 'Also sets values and disconnects clients.' },
  { role: 'admin', says: 'Also manages people and reads this log.' },
]

const people = usePoll(() => api.get<Person[]>('/people'), 10000)
const audit = usePoll(() => api.get<{ entries: AuditEntry[]; intact: boolean; broken_at: number | null }>('/audit?limit=200'), 10000)

const name = ref('')
const role = ref<Role>('viewer')
const password = ref('')
const message = ref('')
const failure = ref('')
const resetting = ref<string | null>(null)
const resetTo = ref('')

async function act(work: () => Promise<unknown>, done: string) {
  message.value = ''
  failure.value = ''
  try {
    await work()
    message.value = done
    await Promise.all([people.reload(), audit.reload()])
  } catch (e) {
    failure.value = (e as Error).message
  }
}

function add() {
  const who = name.value.trim()
  void act(() => api.post('/people', { name: who, role: role.value, password: password.value }), `${who} was added. Give them the password another way; they choose their own at first sign-in.`)
    .then(() => { if (!failure.value) { name.value = ''; password.value = '' } })
}

const setRole = (p: Person, r: Role) => act(() => api.patch(`/people/${encodeURIComponent(p.name)}`, { role: r }), `${p.name} is now ${r}.`)
const setLock = (p: Person, locked: boolean) => act(() => api.patch(`/people/${encodeURIComponent(p.name)}`, { locked }), `${p.name} was ${locked ? 'locked' : 'unlocked'}.`)
const remove = (p: Person) => act(() => api.del(`/people/${encodeURIComponent(p.name)}`), `${p.name} was removed.`)
function reset(p: Person) {
  void act(() => api.patch(`/people/${encodeURIComponent(p.name)}`, { password: resetTo.value }), `${p.name} has a new password and must change it at sign-in.`)
    .then(() => { if (!failure.value) { resetting.value = null; resetTo.value = '' } })
}
</script>

<template>
  <div class="page">
    <div class="page-head">
      <div class="intro">
        <h1 class="h" style="font-size: 34px">People and audit</h1>
        <span>Who may use this console, and everything anyone changed through it.</span>
      </div>
    </div>

    <p v-if="message" class="banner ok" role="status">{{ message }}</p>
    <p v-if="failure" class="banner bad" role="alert">{{ failure }}</p>

    <div class="row" style="align-items: flex-start; gap: 16px">
      <div class="card scroll" style="flex: 3 1 560px; padding: 0">
        <table class="t" style="min-width: 560px">
          <thead><tr><th scope="col">Name</th><th scope="col">Role</th><th scope="col">State</th><th scope="col"></th></tr></thead>
          <tbody>
            <tr v-for="p in people.data.value ?? []" :key="p.name">
              <td><span style="font-weight: 700">{{ p.name }}</span> <span v-if="p.you" class="dim">(you)</span></td>
              <td>
                <select class="in" style="min-height: 32px; width: auto" :value="p.role" :disabled="p.you" :aria-label="`Role of ${p.name}`" @change="setRole(p, ($event.target as HTMLSelectElement).value as Role)">
                  <option v-for="r in ROLES" :key="r.role" :value="r.role">{{ r.role }}</option>
                </select>
              </td>
              <td>
                <span v-if="p.locked" class="pill bad">Locked</span>
                <span v-else-if="p.must_change" class="pill warn">Must choose a password</span>
                <span v-else class="pill ok">Ready</span>
              </td>
              <td>
                <div v-if="!p.you" class="row" style="gap: 6px; justify-content: flex-end">
                  <button class="btn sm" @click="resetting = resetting === p.name ? null : p.name">New password</button>
                  <button class="btn sm" @click="setLock(p, !p.locked)">{{ p.locked ? 'Unlock' : 'Lock' }}</button>
                  <Confirm label="Remove" confirm="Remove" danger small @yes="remove(p)" />
                </div>
                <form v-if="resetting === p.name" class="stack" style="gap: 8px; margin-top: 10px" @submit.prevent="reset(p)">
                  <PasswordField v-model="resetTo" label="Their new password" />
                  <button class="btn p sm" type="submit">Set it</button>
                </form>
              </td>
            </tr>
          </tbody>
        </table>
      </div>

      <form class="card stack" style="flex: 1 1 300px; gap: 12px" @submit.prevent="add">
        <span class="lbl">Add a person</span>
        <label class="field">
          <span class="lbl">Name</span>
          <input v-model="name" class="in" autocomplete="off" spellcheck="false" required />
        </label>
        <fieldset class="stack" style="gap: 6px; border: 0; padding: 0; margin: 0">
          <legend class="lbl" style="margin-bottom: 6px">Role</legend>
          <label v-for="r in ROLES" :key="r.role" style="display: flex; gap: 8px; align-items: flex-start">
            <input v-model="role" type="radio" :value="r.role" style="margin-top: 3px; flex: none" />
            <span><strong>{{ r.role }}</strong> <span class="dim" style="font-size: 13px">{{ r.says }}</span></span>
          </label>
        </fieldset>
        <PasswordField v-model="password" label="First password" />
        <button class="btn p" type="submit">Add</button>
      </form>
    </div>

    <div class="card scroll" style="padding: 0">
      <div class="row" style="justify-content: space-between; padding: 14px 18px 4px">
        <span class="lbl">Audit log</span>
        <span v-if="audit.data.value" class="pill" :class="audit.data.value.intact ? 'ok' : 'bad'">
          {{ audit.data.value.intact ? 'Chain intact' : `Edited or cut at entry ${audit.data.value.broken_at}` }}
        </span>
      </div>
      <table class="t" style="min-width: 640px">
        <thead><tr><th scope="col">When</th><th scope="col">Who</th><th scope="col">Did</th><th scope="col">To</th><th scope="col">From</th></tr></thead>
        <tbody>
          <tr v-for="(e, i) in audit.data.value?.entries ?? []" :key="i">
            <td class="m dim" style="font-size: 12px">{{ date(e.at) }}</td>
            <td style="font-weight: 600">{{ e.actor }}</td>
            <td class="m" style="font-size: 12px">{{ e.action }}</td>
            <td class="m" style="font-size: 12px">{{ e.target }}<span v-if="e.detail" class="dim"> . {{ e.detail }}</span></td>
            <td class="m dim" style="font-size: 12px">{{ e.ip ?? '' }}</td>
          </tr>
        </tbody>
      </table>
    </div>
  </div>
</template>
