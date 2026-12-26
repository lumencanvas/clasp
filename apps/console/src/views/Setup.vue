<script setup lang="ts">
// Make the first admin. The setup token arrives in the link's fragment,
// which never reaches the server's logs, or is pasted from the file the
// server wrote.
import { onMounted, ref } from 'vue'
import { useRouter } from 'vue-router'
import Gate from '../components/Gate.vue'
import PasswordField from '../components/PasswordField.vue'
import { api } from '../lib/api'
import { app, refresh } from '../lib/session'

const router = useRouter()
const token = ref('')
const fromLink = ref(false)
const name = ref(app.state?.setup_name ?? 'admin')
const password = ref('')
const again = ref('')
const error = ref('')
const busy = ref(false)

onMounted(() => {
  const fragment = window.location.hash.slice(1)
  if (fragment) {
    token.value = fragment
    fromLink.value = true
    router.replace({ hash: '' })
  }
})

async function submit() {
  error.value = ''
  if (password.value !== again.value) {
    error.value = 'The two passwords differ.'
    return
  }
  busy.value = true
  try {
    await api.post('/setup', { token: token.value.trim(), name: name.value.trim(), password: password.value })
    await refresh()
    router.push('/')
  } catch (e) {
    error.value = (e as Error).message
  } finally {
    busy.value = false
  }
}
</script>

<template>
  <Gate title="Set up the console" intro="No one can sign in yet. Choose the first admin's name and password; you can add people and change both later.">
    <form class="stack" style="gap: 14px" @submit.prevent="submit">
      <label v-if="!fromLink" class="field">
        <span class="lbl">Setup token</span>
        <input v-model="token" class="in" autocomplete="off" spellcheck="false" required />
        <span class="dim" style="font-size: 13px">The server printed a setup link when it started, and wrote the token to <code>setup-token</code> in the console's data folder. It works once, for 30 minutes; restart the server for a new one.</span>
      </label>
      <div v-else class="banner info" style="box-shadow: none; padding: 10px 14px">
        <span class="m" style="font-size: 12px">Setup token taken from the link.</span>
      </div>
      <label class="field">
        <span class="lbl">Admin name</span>
        <input v-model="name" class="in" autocomplete="username" spellcheck="false" required />
      </label>
      <PasswordField v-model="password" label="Password" />
      <label class="field">
        <span class="lbl">Password again</span>
        <input v-model="again" class="in" type="password" autocomplete="new-password" required />
      </label>
      <p v-if="error" class="error" role="alert" style="margin: 0">{{ error }}</p>
      <button class="btn p" type="submit" :disabled="busy" style="justify-content: center">
        {{ busy ? 'Setting up...' : 'Create admin and sign in' }}
      </button>
    </form>
  </Gate>
</template>
