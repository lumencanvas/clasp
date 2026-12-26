<script setup lang="ts">
// The frame of the pages shown before the console proper: setup, sign-in
// and choosing a password.
defineProps<{ title: string; intro?: string }>()
</script>

<template>
  <div class="gate">
    <div class="card box">
      <div class="row" style="gap: 10px">
        <svg width="30" height="30" viewBox="0 0 32 32" aria-hidden="true">
          <rect width="32" height="32" fill="var(--ink)" />
          <rect x="6" y="6" width="20" height="20" fill="none" stroke="var(--teal)" stroke-width="3" />
          <rect x="13" y="13" width="6" height="6" fill="var(--teal)" />
        </svg>
        <span class="lbl">CLASP Console</span>
      </div>
      <h1 class="h" style="font-size: 30px">{{ title }}</h1>
      <p v-if="intro" class="dim" style="margin: 0">{{ intro }}</p>
      <slot />
    </div>
  </div>
</template>

<style scoped>
.gate { min-height: 100vh; display: grid; place-items: center; padding: 24px; }
.box { width: min(460px, 100%); display: flex; flex-direction: column; gap: 16px; box-shadow: 6px 6px 0 var(--sh); padding: 28px; }
</style>
