<script setup lang="ts">
// Send a value or an event from the console, then see the same thing as
// code. A set may be made conditional on the revision it expects.
import { computed, ref } from 'vue'
import { api } from '../lib/api'
import { wsUrl } from '../lib/reach'
import { code, languages, type Language, type Send } from '../lib/sendcode'
import { allows, has } from '../lib/session'

const kind = ref<'set' | 'publish'>('set')
const address = ref('')
const draft = ref('')
const ifRevision = ref('')
const note = ref('')
const error = ref('')
const last = ref<Send | null>(null)
const lang = ref<Language>('JavaScript')

function parsed(): unknown {
  if (!draft.value.trim()) return null
  try {
    return JSON.parse(draft.value)
  } catch {
    return draft.value
  }
}

async function send() {
  note.value = ''
  error.value = ''
  const a = address.value.trim()
  const value = parsed()
  try {
    if (kind.value === 'set') {
      const body: Record<string, unknown> = { address: a, value }
      if (ifRevision.value.trim()) body.if_revision = Number(ifRevision.value)
      const r = await api.post<{ revision: number }>('/params', body)
      note.value = `Set. Revision ${r.revision}.`
    } else {
      const r = await api.post<{ reached: number }>('/publish', { address: a, value })
      note.value = r.reached === 1 ? 'Sent to 1 client here.' : `Sent to ${r.reached} clients here.`
    }
    const revision = kind.value === 'set' && ifRevision.value.trim() ? Number(ifRevision.value) : undefined
    last.value = { kind: kind.value, address: a, value, url: wsUrl(), token: has('auth'), ifRevision: revision }
  } catch (e) {
    error.value = (e as Error).message
  }
}

const lines = computed(() => (last.value ? code(lang.value, last.value) : ''))
</script>

<template>
  <form class="card stack" style="gap: 10px" @submit.prevent="send">
    <span class="lbl">Send a signal</span>
    <div class="seg" role="group" aria-label="What to send">
      <button type="button" class="btn" :aria-pressed="kind === 'set'" @click="kind = 'set'">Set a value</button>
      <button type="button" class="btn" :aria-pressed="kind === 'publish'" @click="kind = 'publish'">Publish an event</button>
    </div>
    <label class="field">
      <span class="lbl">Address</span>
      <input v-model="address" class="in" placeholder="/stage/cue/go" required spellcheck="false" />
    </label>
    <label class="field">
      <span class="lbl">Value, as JSON{{ kind === 'publish' ? ' (may be empty)' : '' }}</span>
      <input v-model="draft" class="in" placeholder='0.5, true, "text" or {"a": 1}' spellcheck="false" />
    </label>
    <label v-if="kind === 'set'" class="field">
      <span class="lbl">Only if the revision is (optional)</span>
      <input v-model="ifRevision" class="in" inputmode="numeric" pattern="[0-9]*" placeholder="leave empty to always set" />
    </label>
    <p v-if="error" class="error" role="alert" style="margin: 0">{{ error }}</p>
    <p v-if="note" role="status" style="margin: 0; color: var(--ok); font-weight: 600">{{ note }}</p>
    <button class="btn p" type="submit">{{ kind === 'set' ? 'Set' : 'Publish' }}</button>
    <span class="dim" style="font-size: 12px">Delivered like any client's, run through the rules, and in the audit log under your name. {{ kind === 'publish' ? 'Events are not stored: only clients listening now receive them.' : '' }}</span>

    <div v-if="last" class="stack" style="gap: 6px; border-top: 1.5px solid var(--line); padding-top: 10px">
      <span class="lbl">Same thing from code</span>
      <div class="seg" role="group" aria-label="Language">
        <button v-for="l in languages" :key="l" type="button" class="btn sm" :aria-pressed="lang === l" @click="lang = l">{{ l }}</button>
      </div>
      <pre class="m code">{{ lines }}</pre>
      <span v-if="lang === 'Console API'" class="dim" style="font-size: 12px">The call this page made, from a script: make it a key on <RouterLink to="/people">People</RouterLink><template v-if="!allows('manage_people')"> (an admin does)</template>.</span>
    </div>
  </form>
</template>

<style scoped>
.code { margin: 0; padding: 10px; background: var(--warm); border: 1.5px solid var(--line); font-size: 12px; overflow: auto; white-space: pre; }
</style>
