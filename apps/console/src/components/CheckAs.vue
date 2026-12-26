<script setup lang="ts">
// May this client read or write that address, which of its scopes says
// so, and for a write with a value, do the app's write rules let it
// through? Asked of the router without sending anything.
import { onMounted, ref, shallowRef } from 'vue'
import { api, type Session } from '../lib/api'

const sessions = shallowRef<Session[]>([])
const session = ref('')
const action = ref<'read' | 'set' | 'publish'>('read')
const address = ref('')
const value = ref('')
interface Answer {
  allowed: boolean
  scope: string | null
  open: boolean
  write_rules: { passed: boolean; reason: string | null } | null
}
const answer = ref<Answer | null>(null)
const asked = ref<{ action: string; value: boolean }>({ action: 'read', value: false })
const error = ref('')

onMounted(async () => {
  try {
    sessions.value = (await api.get<Session[]>('/sessions')).filter((s) => !s.internal)
    if (sessions.value.length) session.value = sessions.value[0].id
  } catch (e) {
    error.value = (e as Error).message
  }
})

async function ask() {
  error.value = ''
  answer.value = null
  const query = new URLSearchParams({ session: session.value, action: action.value, address: address.value.trim() })
  const withValue = action.value !== 'read' && value.value.trim() !== ''
  if (withValue) query.set('value', value.value.trim())
  asked.value = { action: action.value, value: withValue }
  try {
    answer.value = await api.get(`/check?${query}`)
  } catch (e) {
    error.value = (e as Error).message
  }
}

const verbs = { read: 'receive', set: 'set', publish: 'publish to' }
</script>

<template>
  <form class="card stack" style="gap: 10px" @submit.prevent="ask">
    <span class="lbl">Check as a client</span>
    <span class="dim" style="font-size: 12px">Ask whether a connected client may do something, without sending anything.</span>
    <label class="field">
      <span class="lbl">Client</span>
      <select v-model="session" class="in" required>
        <option v-for="s in sessions" :key="s.id" :value="s.id">{{ s.subject ?? s.name }} ({{ s.transport ?? 'other' }})</option>
      </select>
    </label>
    <div class="seg" role="group" aria-label="Action">
      <button v-for="(verb, key) in verbs" :key="key" type="button" class="btn sm" :aria-pressed="action === key" @click="action = key">{{ verb }}</button>
    </div>
    <label class="field">
      <span class="lbl">Address</span>
      <input v-model="address" class="in" placeholder="/stage/dimmer" required spellcheck="false" />
    </label>
    <label v-if="action !== 'read'" class="field">
      <span class="lbl">Value (optional, JSON)</span>
      <input v-model="value" class="in m" placeholder='{"text": "hello"}' spellcheck="false" />
      <span class="dim" style="font-size: 12px">With a value, the app's write rules are asked too, against the values held now.</span>
    </label>
    <button class="btn" type="submit" :disabled="!sessions.length">Check</button>
    <span v-if="!sessions.length && !error" class="dim">No client is connected.</span>
    <p v-if="error" class="error" role="alert" style="margin: 0">{{ error }}</p>
    <div v-if="answer" class="banner" :class="answer.allowed ? 'ok' : 'bad'" role="status">
      <div class="stack" style="gap: 2px">
        <b>{{ answer.allowed ? 'Yes' : 'No' }}</b>
        <span v-if="answer.open">This relay checks no scopes for it: sign-in is off, or it came in without a token where that is allowed.</span>
        <span v-else-if="answer.scope">Its scope <code>{{ answer.scope }}</code> allows it.</span>
        <span v-else>None of its scopes allows it.</span>
        <template v-if="asked.action !== 'read'">
          <span v-if="answer.write_rules?.passed">The app's write rules let this value through.</span>
          <span v-else-if="answer.write_rules">The app's write rules refuse it: {{ answer.write_rules.reason }}</span>
          <span v-else-if="asked.value" class="dim" style="font-size: 12px">This relay has no app write rules.</span>
          <span v-else class="dim" style="font-size: 12px">Give a value to ask the app's write rules too.</span>
        </template>
      </div>
    </div>
  </form>
</template>
