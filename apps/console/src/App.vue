<script setup lang="ts">
import { computed } from 'vue'
import { useRoute } from 'vue-router'
import Shell from './components/Shell.vue'
import { app } from './lib/session'

const route = useRoute()
const bare = computed(() => route.meta.bare === true)
</script>

<template>
  <div v-if="!app.loaded" class="empty m">Opening the console...</div>
  <RouterView v-else-if="bare" />
  <Shell v-else>
    <RouterView />
  </Shell>
</template>
