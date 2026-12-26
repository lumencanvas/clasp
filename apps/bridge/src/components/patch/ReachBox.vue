<script setup lang="ts">
// How the other side finds this device: the values to type into TouchOSC,
// a desk or a script, each one copyable.
import { computed } from 'vue'
import { reachOf } from '../../lib/reach'
import type { Side } from '../../lib/patch-model'
import { useNetwork } from '../../composables/useNetwork'
import { useNotifications } from '../../composables/useNotifications'

const props = defineProps<{ protocol: string; side: Side; config: Record<string, any> }>()
const emit = defineEmits<{ openUp: [] }>()

const { lan } = useNetwork()
const { notify } = useNotifications()
const reach = computed(() => reachOf(props.protocol, props.side, props.config, lan.value))

async function copy(v: string) {
  await navigator.clipboard.writeText(v).catch(() => {})
  notify(`Copied ${v}`, 'success')
}

// A token stays off the screen (a shared screen, a projector); Copy still gives it whole.
function masked(v: string): string {
  return v.replace(/\S+$/, '\u2022'.repeat(8))
}
</script>

<template>
  <section v-if="reach" class="reach" aria-label="How to connect it">
    <b class="pb-eyebrow">Connect it</b>
    <p>{{ reach.say }}</p>
    <dl v-if="reach.lines.length">
      <template v-for="l in reach.lines" :key="l.label + l.value">
        <dt>{{ l.label }}</dt>
        <dd>
          <code>{{ l.secret ? masked(l.value) : l.value }}</code>
          <button type="button" class="pb-btn small quiet" :aria-label="`Copy ${l.label}`" @click="copy(l.value)">Copy</button>
        </dd>
      </template>
    </dl>
    <p v-if="reach.warn" class="warn">
      {{ reach.warn }}
      <button type="button" class="pb-btn small" @click="emit('openUp')">Let other computers in</button>
    </p>
  </section>
</template>

<style scoped>
.reach { margin-top: var(--sp4); padding: var(--sp3) var(--sp4); border-radius: var(--r-card); background: var(--verdigris-wash); border: 1.5px solid var(--verdigris-rule); }
.reach p { margin: 4px 0 0; color: var(--ink); font: 500 14px/1.45 var(--font-body); }
dl { display: grid; grid-template-columns: max-content 1fr; gap: 6px var(--sp3); margin: var(--sp2) 0 0; align-items: center; }
dt { color: var(--graphite); font: 600 13px/1 var(--font-body); }
dd { margin: 0; display: flex; align-items: center; gap: var(--sp2); min-width: 0; }
code { font: 600 15px/1.3 var(--font-code); color: var(--ink); overflow-wrap: anywhere; user-select: all; }
.warn { display: flex; flex-direction: column; align-items: flex-start; gap: 6px; margin-top: var(--sp2) !important; color: var(--ember) !important; }
</style>
