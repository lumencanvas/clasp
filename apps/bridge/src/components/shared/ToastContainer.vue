<script setup lang="ts">
// Toasts: each says what changed. Errors stay until dismissed or replaced.
import { useNotifications } from '../../composables/useNotifications'

const { notifications, dismiss } = useNotifications()
</script>

<template>
  <div class="toasts" role="status" aria-live="polite">
    <TransitionGroup name="toast">
      <div v-for="n in notifications" :key="n.id" class="toast" :class="n.type">
        <span class="mark" aria-hidden="true" />
        <span class="msg">{{ n.message }}</span>
        <button class="x" aria-label="Dismiss" @click="dismiss(n.id)">&times;</button>
      </div>
    </TransitionGroup>
  </div>
</template>

<style scoped>
.toasts {
  position: fixed;
  left: 50%;
  bottom: 62px;
  transform: translateX(-50%);
  z-index: 100;
  display: flex;
  flex-direction: column-reverse;
  align-items: center;
  gap: var(--sp2);
  pointer-events: none;
}
.toast {
  pointer-events: auto;
  display: flex;
  align-items: center;
  gap: var(--sp3);
  max-width: min(640px, calc(100vw - 48px));
  padding: var(--sp3) var(--sp3) var(--sp3) var(--sp4);
  border: 1.5px solid var(--rule);
  border-radius: var(--r-card);
  background: var(--leaf);
  color: var(--ink);
  box-shadow: var(--block-hi);
  font: 600 14px/1.4 var(--font-body);
}
.mark { width: 10px; height: 10px; border-radius: 50%; flex: none; background: var(--verdigris); }
.toast.error { border-color: var(--ember-rule); background: var(--ember-wash); }
.toast.error .mark { background: var(--ember); }
.toast.warning .mark { background: var(--amber); }
.toast.info .mark { background: var(--pigment-sky); }
.x { border: 0; background: none; color: var(--pencil); font: 400 20px/1 var(--font-body); cursor: pointer; padding: 0 4px; }
.x:hover { color: var(--ink); }
.toast-enter-active, .toast-leave-active { transition: opacity .2s, transform .2s; }
.toast-enter-from, .toast-leave-to { opacity: 0; transform: translateY(8px); }
</style>
