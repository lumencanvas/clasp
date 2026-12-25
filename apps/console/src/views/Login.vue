<script setup lang="ts">
import { ref } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import Gate from '../components/Gate.vue'
import { api } from '../lib/api'
import { refresh } from '../lib/session'

const route = useRoute()
const router = useRouter()
const name = ref('')
const password = ref('')
const error = ref('')
const busy = ref(false)

async function submit() {
  error.value = ''
  busy.value = true
  try {
    await api.post('/login', { name: name.value.trim(), password: password.value })
    password.value = ''
    const state = await refresh()
    const next = typeof route.query.next === 'string' && route.query.next.startsWith('/') ? route.query.next : '/'
    router.push(state.me?.must_change ? '/password' : next)
  } catch (e) {
    error.value = (e as Error).message
  } finally {
    busy.value = false
  }
}
</script>

<template>
  <Gate title="Sign in">
    <form class="stack" style="gap: 14px" @submit.prevent="submit">
      <label class="field">
        <span class="lbl">Name</span>
        <input v-model="name" class="in" autocomplete="username" spellcheck="false" autofocus required />
      </label>
      <label class="field">
        <span class="lbl">Password</span>
        <input v-model="password" class="in" type="password" autocomplete="current-password" required />
      </label>
      <p v-if="error" class="error" role="alert" style="margin: 0">{{ error }}</p>
      <button class="btn p" type="submit" :disabled="busy" style="justify-content: center">
        {{ busy ? 'Checking...' : 'Sign in' }}
      </button>
      <span class="dim" style="font-size: 13px">Forgot it? An admin can set a new one. On the server, <code>--console-reset-password &lt;name&gt;</code> sets one from the command line.</span>
    </form>
  </Gate>
</template>
