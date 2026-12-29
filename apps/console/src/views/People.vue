<script setup lang="ts">
import { ref } from 'vue'
import ApiKeysPanel from '../components/ApiKeysPanel.vue'
import AuditPanel from '../components/AuditPanel.vue'
import Confirm from '../components/Confirm.vue'
import PasswordField from '../components/PasswordField.vue'
import { api, type Person, type Role } from '../lib/api'
import { usePoll } from '../lib/poll'

const ROLES: { role: Role; says: string }[] = [
  { role: 'viewer', says: 'Sees every page and the live tap. Changes nothing.' },
  { role: 'developer', says: 'Works only in the namespaces you give: sees, taps and sets values there, and makes client keys and rules there.' },
  { role: 'operator', says: 'Also sets values and disconnects clients.' },
  { role: 'admin', says: 'Also manages people and reads this log.' },
]

const people = usePoll(() => api.get<Person[]>('/people'), 10000)
const audit = ref<InstanceType<typeof AuditPanel> | null>(null)

const name = ref('')
const role = ref<Role>('viewer')
const password = ref('')
const message = ref('')
const failure = ref('')
const resetting = ref<string | null>(null)
const resetTo = ref('')
const spaces = ref('')
// The person whose namespaces are open to change, and the role they get
// with them when made a developer from the table.
const placing = ref<string | null>(null)
const placingRole = ref<Role | null>(null)
const placeTo = ref('')

const split = (text: string) => text.split(/[\s,]+/).filter(Boolean)

async function act(work: () => Promise<unknown>, done: string) {
  message.value = ''
  failure.value = ''
  try {
    await work()
    message.value = done
    await Promise.all([people.reload(), audit.value?.reload()])
  } catch (e) {
    failure.value = (e as Error).message
  }
}

function add() {
  const who = name.value.trim()
  const namespaces = role.value === 'developer' ? split(spaces.value) : []
  void act(() => api.post('/people', { name: who, role: role.value, password: password.value, namespaces }), `${who} was added. Give them the password another way; they choose their own at first sign-in.`)
    .then(() => { if (!failure.value) { name.value = ''; password.value = ''; spaces.value = '' } })
}

function setRole(p: Person, r: Role) {
  // A developer needs somewhere to work first.
  if (r === 'developer' && !p.namespaces.length) {
    place(p, r)
    return
  }
  void act(() => api.patch(`/people/${encodeURIComponent(p.name)}`, { role: r }), `${p.name} is now ${r}.`)
}
function place(p: Person, r: Role | null = null) {
  placing.value = p.name
  placingRole.value = r
  placeTo.value = p.namespaces.join(' ')
}
function unplace() {
  placing.value = null
  placingRole.value = null
}
function saveSpaces(p: Person) {
  const body: Record<string, unknown> = { namespaces: split(placeTo.value) }
  if (placingRole.value) body.role = placingRole.value
  void act(() => api.patch(`/people/${encodeURIComponent(p.name)}`, body), '')
    .then(() => {
      if (failure.value) return
      // Say what was kept: /myapp/** is kept as /myapp.
      const kept = people.data.value?.find((x) => x.name === p.name)?.namespaces ?? []
      message.value = `${p.name} works in ${kept.join(', ')}. Their sign-ins ended, so they sign in again.`
      unplace()
    })
}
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
                <select class="in" style="min-height: 32px; width: auto" :value="placing === p.name && placingRole ? placingRole : p.role" :disabled="p.you" :aria-label="`Role of ${p.name}`" @change="setRole(p, ($event.target as HTMLSelectElement).value as Role)">
                  <option v-for="r in ROLES" :key="r.role" :value="r.role">{{ r.role }}</option>
                </select>
                <div v-if="p.role === 'developer' && placing !== p.name" class="row" style="gap: 6px; margin-top: 6px">
                  <span class="m" style="font-size: 12px">in {{ p.namespaces.join(', ') }}</span>
                  <button class="btn sm" :aria-label="`Change where ${p.name} works`" @click="place(p)">Change</button>
                </div>
                <form v-if="placing === p.name" class="stack" style="gap: 6px; margin-top: 8px" @submit.prevent="saveSpaces(p)">
                  <label class="field">
                    <span class="lbl">Works in</span>
                    <input v-model="placeTo" class="in m" placeholder="/myapp" spellcheck="false" autocomplete="off" required />
                  </label>
                  <span class="dim" style="font-size: 12px">Address prefixes, separated by spaces. Each includes everything under it.</span>
                  <div class="row" style="gap: 6px">
                    <button class="btn p sm" type="submit">{{ placingRole ? 'Make them a developer' : 'Save' }}</button>
                    <button class="btn sm" type="button" @click="unplace">Cancel</button>
                  </div>
                </form>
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
                  <Confirm label="Remove" confirm="Remove, with their script keys" danger small @yes="remove(p)" />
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
        <label v-if="role === 'developer'" class="field">
          <span class="lbl">Works in</span>
          <input v-model="spaces" class="in m" placeholder="/myapp" spellcheck="false" autocomplete="off" required />
          <span class="dim" style="font-size: 12px">Address prefixes, separated by spaces. Each includes everything under it.</span>
        </label>
        <PasswordField v-model="password" label="First password" />
        <button class="btn p" type="submit">Add</button>
      </form>
    </div>

    <ApiKeysPanel @changed="audit?.reload()" />

    <AuditPanel ref="audit" />
  </div>
</template>
