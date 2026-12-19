<script setup>
import DemoNav from './components/DemoNav.vue'
import AuthModal from './components/AuthModal.vue'
import { ref, watch } from 'vue'
import { useRoute } from 'vue-router'
import { useRelay } from './composables/useRelay.js'

const { authToken, sessionExpired } = useRelay()
const showAuth = ref(false)
const route = useRoute()

// The demos need a relay connection; the home page that lists them does not.
watch(() => route.path, (path) => {
  if (route.matched.length && path !== '/' && !authToken.value) showAuth.value = true
}, { immediate: true })

// A registered user's token was refused (expired or revoked): sign in again.
watch(sessionExpired, (expired) => { if (expired) showAuth.value = true })
</script>

<template>
  <DemoNav @auth="showAuth = true" />
  <router-view />
  <AuthModal v-if="showAuth" @close="showAuth = false" />
</template>
