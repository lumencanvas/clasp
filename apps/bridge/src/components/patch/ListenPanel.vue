<script setup lang="ts">
// Learning, traffic first: move a control and it shows up here; keep the
// ones you want as jacks.
import { computed, ref } from 'vue'
import { usePatch, type Device, type Heard } from '../../composables/usePatch'
import { useUi } from '../../composables/useUi'
import { useConnections } from '../../composables/useConnections'
import { readout } from '../../lib/readout'
import { endpointOn } from '../../lib/patch-model'
import { guessType, nativeRange, sigColor } from '../../lib/signal-types'
import PIcon from './PIcon.vue'
import ReachBox from './ReachBox.vue'

const props = defineProps<{ device: Device }>()
const emit = defineEmits<{ done: [] }>()

const { heard, keepHeard, addJack, stopLearning, tick } = usePatch()
const { mode } = useUi()
const { connections } = useConnections()

const names = ref<Record<string, string>>({})
const typed = ref('')

function keyOf(h: Heard) {
  return h.note === undefined ? h.address : `${h.address}#${h.note}`
}

function suggest(h: Heard): string {
  const midi = h.address.match(/\/cc\/(\d+)$/)
  if (midi) return `CC ${midi[1]}`
  if (h.note !== undefined) return `Note ${h.note}`
  if (/\/bend$/.test(h.address)) return 'Pitch bend'
  const dmx = h.address.match(/\/(\d+)\/(\d+)$/)
  if (dmx && ['artnet', 'sacn', 'dmx'].includes(h.protocol)) return `Channel ${dmx[2]}`
  // `/1/fader1` reads as Fader 1; `/sensors/kitchen/temp` as Kitchen temp.
  const parts = h.address.split('/').filter(Boolean)
  const tail = parts[parts.length - 1] ?? h.address
  const word = tail.match(/^([a-z]+)[_-]?(\d+)$/i)
  const text = word ? `${word[1]} ${word[2]}` : parts.slice(-2).filter((p) => !/^\d+$/.test(p)).join(' ')
  const clean = (text || tail).replace(/[_-]+/g, ' ')
  return clean.charAt(0).toUpperCase() + clean.slice(1)
}

const already = computed(() => new Set(props.device.jacks.map((j) => `${j.endpoint.address}#${j.endpoint.midiNumber ?? ''}`)))

const list = computed(() => {
  void tick.value
  return heard.value
    .filter((h) => !already.value.has(`${h.address}#${h.note ?? ''}`))
    .slice()
    .sort((a, b) => b.at - a.at)
})

function keep(h: Heard) {
  const name = names.value[keyOf(h)]?.trim() || suggest(h)
  keepHeard(props.device.id, h, name)
}

// Keeping everything heard is the end of listening: the board comes back.
function keepAll() {
  for (const h of list.value) keep(h)
  done()
}

function addTyped() {
  const address = typed.value.trim()
  if (!address) return
  const conn = (connections.value as any[]).find((c) => c.id === props.device.id) ?? null
  const endpoint = endpointOn(conn, 'in', { address })
  const range = nativeRange(endpoint.protocol, endpoint.address!)
  addJack(props.device.id, 'in', {
    name: address.split('/').filter(Boolean).pop() ?? address,
    endpoint,
    type: guessType(endpoint.protocol, endpoint.address!, 0),
    ...range,
  })
  typed.value = ''
}

function done() {
  stopLearning()
  emit('done')
}
</script>

<template>
  <section class="listen pb-card" aria-live="polite">
    <header>
      <span class="ear"><PIcon name="ear" :size="20" /></span>
      <div>
        <h2>Listening to {{ device.name }}</h2>
        <p>Move a control, hit a pad or send a message. Whatever moves shows up here.</p>
      </div>
    </header>
    <ul v-if="list.length" class="heard">
      <li v-for="h in list" :key="keyOf(h)" :class="{ recent: Date.now() - h.at < 600 }">
        <span class="type" :style="{ background: sigColor(guessType(h.protocol, h.address, h.value)) }" />
        <input
          v-model="names[keyOf(h)]"
          class="pb-input prose"
          :placeholder="suggest(h)"
          :aria-label="`Name for ${h.address}`"
          @keydown.enter="keep(h)"
        />
        <code v-if="mode === 'pro'" :title="h.address">{{ h.address }}</code>
        <span class="pb-readout">{{ readout(h.value) }}</span>
        <button class="pb-btn small" @click="keep(h)">Keep</button>
      </li>
    </ul>
    <template v-else>
      <p class="waiting"><span class="pb-dot busy" /> Nothing yet.</p>
      <ReachBox v-if="device.connection" :protocol="device.protocol" side="in" :config="device.connection" />
    </template>
    <div v-if="mode === 'pro'" class="typed">
      <input v-model="typed" class="pb-input" placeholder="or type an address: /1/fader1" spellcheck="false" @keydown.enter="addTyped" />
      <button class="pb-btn small" :disabled="!typed.trim()" @click="addTyped">Add</button>
    </div>
    <footer>
      <button v-if="list.length > 1" class="pb-btn" @click="keepAll">Keep all {{ list.length }}</button>
      <button class="pb-btn primary" @click="done">Done</button>
    </footer>
  </section>
</template>

<style scoped>
.listen {
  width: min(560px, 100%);
  max-height: 100%;
  display: flex;
  flex-direction: column;
  border-color: var(--verdigris);
  box-shadow: 0 0 0 4px var(--verdigris-wash), var(--block-hi);
}
header { display: flex; gap: var(--sp3); padding: var(--sp4); border-bottom: 1.5px solid var(--seam); }
.ear { display: grid; place-items: center; width: 40px; height: 40px; flex: none; border-radius: 50%; background: var(--verdigris-wash); color: var(--verdigris); animation: pb-blink 1.6s infinite; }
h2 { font: 600 18px/1.2 var(--font-display); }
header p { color: var(--graphite); font: 500 13px/1.4 var(--font-body); margin-top: 2px; }
.heard { list-style: none; overflow: auto; padding: var(--sp2) var(--sp3); }
.heard li { display: flex; align-items: center; gap: var(--sp2); padding: 6px 0; }
.heard li.recent .pb-readout { background: var(--verdigris-wash); }
.heard .pb-input { flex: 1; height: 30px; }
.heard code { max-width: 170px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font: 500 11px/1 var(--font-code); color: var(--pencil); }
.type { width: 9px; height: 9px; border-radius: 2px; flex: none; }
.waiting { display: flex; align-items: center; gap: var(--sp2); padding: var(--sp5) var(--sp4); color: var(--graphite); font: 600 14px/1.4 var(--font-body); }
.typed { display: flex; gap: var(--sp2); padding: var(--sp2) var(--sp3); border-top: 1.5px solid var(--seam); }
footer { display: flex; justify-content: flex-end; gap: var(--sp2); padding: var(--sp3); border-top: 1.5px solid var(--seam); background: var(--paper-worn); border-radius: 0 0 var(--r-card) var(--r-card); }
</style>
