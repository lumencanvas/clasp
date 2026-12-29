<script setup lang="ts">
// The first step of setting up a category of several protocols: what the
// device is. Each kind says what it covers, so nobody needs to know the
// protocol's name to pick it.
import type { Kind } from '../../lib/industrial'
import { useDiagnostics } from '../../composables/useDiagnostics'

defineProps<{ kinds: Kind[] }>()
const emit = defineEmits<{ choose: [kind: Kind] }>()

const { protocolAvailable } = useDiagnostics()
</script>

<template>
  <ul class="kinds">
    <li v-for="k in kinds" :key="k.protocol">
      <button
        type="button"
        class="kind"
        :disabled="!protocolAvailable(k.protocol)"
        :title="protocolAvailable(k.protocol) ? '' : 'This build of the Bridge does not include it.'"
        @click="emit('choose', k)"
      >
        <b>{{ k.title }}</b>
        <span>{{ k.blurb }}</span>
        <code>{{ protocolAvailable(k.protocol) ? k.tech : 'not in this build' }}</code>
      </button>
    </li>
  </ul>
</template>

<style scoped>
.kinds { display: flex; flex-direction: column; gap: var(--sp2); margin: 0; padding: 0; list-style: none; }
.kind {
  width: 100%;
  display: flex; flex-direction: column; gap: 3px;
  padding: var(--sp3) var(--sp4);
  border: 1.5px solid var(--rule); border-radius: var(--r-ctl);
  background: var(--leaf); color: var(--ink);
  text-align: left; cursor: pointer;
}
.kind:hover:not(:disabled) { border-color: var(--verdigris); }
.kind:disabled { opacity: .55; cursor: default; background: var(--paper-worn); }
.kind b { font: 700 15px/1.2 var(--font-body); }
.kind span { color: var(--graphite); font: 500 13px/1.35 var(--font-body); }
.kind code { color: var(--pencil); font: 500 11px/1.3 var(--font-code); margin-top: 2px; }
</style>
