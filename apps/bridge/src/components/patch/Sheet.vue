<script setup lang="ts">
// A modal sheet: Escape or the scrim closes it, focus goes into it.
import { onBeforeUnmount, onMounted, ref } from 'vue'
import PIcon from './PIcon.vue'

defineProps<{ title: string; subtitle?: string; wide?: boolean }>()
const emit = defineEmits<{ close: [] }>()

const box = ref<HTMLElement | null>(null)
let before: Element | null = null

function key(e: KeyboardEvent) {
  if (e.key === 'Escape') {
    e.stopPropagation()
    emit('close')
  }
}

onMounted(() => {
  before = document.activeElement
  window.addEventListener('keydown', key, true)
  const first = box.value?.querySelector<HTMLElement>('input, select, textarea, .body button:not(:disabled)')
  ;(first ?? box.value)?.focus()
})
onBeforeUnmount(() => {
  window.removeEventListener('keydown', key, true)
  ;(before as HTMLElement | null)?.focus?.()
})
</script>

<template>
  <div class="pb-scrim" @pointerdown.self="emit('close')">
    <section ref="box" class="pb-sheet" :class="{ wide }" role="dialog" aria-modal="true" :aria-label="title" tabindex="-1">
      <header>
        <div>
          <h2>{{ title }}</h2>
          <p v-if="subtitle">{{ subtitle }}</p>
        </div>
        <button class="pb-icon" aria-label="Close" @click="emit('close')"><PIcon name="close" :size="18" /></button>
      </header>
      <div class="body"><slot /></div>
      <footer v-if="$slots.footer"><slot name="footer" /></footer>
    </section>
  </div>
</template>

<style scoped>
.pb-sheet { width: min(560px, calc(100vw - 48px)); outline: none; }
.pb-sheet.wide { width: min(760px, calc(100vw - 48px)); }
</style>
