<script setup>
import DemoNav from './components/DemoNav.vue'
import AuthModal from './components/AuthModal.vue'
import { ref, onMounted, watch } from 'vue'
import { useRelay } from './composables/useRelay.js'

const { authToken, sessionExpired } = useRelay()
const showAuth = ref(false)

onMounted(() => {
  if (!authToken.value) showAuth.value = true
})

// A registered user's token was refused (expired or revoked): sign in again.
watch(sessionExpired, (expired) => { if (expired) showAuth.value = true })
</script>

<template>
  <DemoNav @auth="showAuth = true" />
  <router-view />
  <AuthModal v-if="showAuth" @close="showAuth = false" />
</template>
