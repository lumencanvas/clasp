<script setup lang="ts">
import { computed, ref } from 'vue'
import { useRouter } from 'vue-router'
import Gate from '../components/Gate.vue'
import PasswordField from '../components/PasswordField.vue'
import { api } from '../lib/api'
import { app, refresh } from '../lib/session'

const router = useRouter()
const current = ref('')
const fresh = ref('')
const again = ref('')
const error = ref('')
const busy = ref(false)
const forced = computed(() => app.state?.me?.must_change === true)

async function submit() {
  error.value = ''
  if (fresh.value !== again.value) {
    error.value = 'The two new passwords differ.'
    return
  }
  busy.value = true
  try {
    await api.post('/password', { current: current.value, new: fresh.value })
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
  <Gate
    :title="forced ? 'Choose your password' : 'Change your password'"
    :intro="forced ? 'An admin set your first password. Choose one only you know before going on.' : 'Your other sign-ins end when you change it.'"
  >
    <form class="stack" style="gap: 14px" @submit.prevent="submit">
      <label class="field">
        <span class="lbl">Current password</span>
        <input v-model="current" class="in" type="password" autocomplete="current-password" required />
      </label>
      <PasswordField v-model="fresh" label="New password" />
      <label class="field">
        <span class="lbl">New password again</span>
        <input v-model="again" class="in" type="password" autocomplete="new-password" required />
      </label>
      <p v-if="error" class="error" role="alert" style="margin: 0">{{ error }}</p>
      <div class="row">
        <button class="btn p" type="submit" :disabled="busy">{{ busy ? 'Saving...' : 'Save password' }}</button>
        <RouterLink v-if="!forced" to="/" class="btn">Back</RouterLink>
      </div>
    </form>
  </Gate>
</template>
