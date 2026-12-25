<script setup lang="ts">
// The patchbay: inputs on the left, outputs on the right, cables between.
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { useRouter } from 'vue-router'
import type { Connection, SignalRoute } from '../../lib/types'
import { usePatch, TEST, type Device } from '../../composables/usePatch'
import { useRoutes } from '../../composables/useRoutes'
import { useUi } from '../../composables/useUi'
import { useStudio } from '../../composables/useStudio'
import { CATEGORIES, type Category } from '../../lib/catalog'
import { STUDIO, jackKey, type Jack, type Side } from '../../lib/patch-model'
import type { Recipe } from '../../lib/recipes'
import { SIG_ORDER, SIG_TYPES, sigColor, type SigType } from '../../lib/signal-types'
import { usePatchFile } from '../../composables/usePatchFile'
import TopBar from './TopBar.vue'
import DeviceCard from './DeviceCard.vue'
import CableLayer from './CableLayer.vue'
import Inspector from './Inspector.vue'
import AddPicker from './AddPicker.vue'
import DeviceSheet from './DeviceSheet.vue'
import JackSheet from './JackSheet.vue'
import ListenPanel from './ListenPanel.vue'
import StudioSheet from './StudioSheet.vue'
import RecipeSheet from './RecipeSheet.vue'
import ExtraSheet from './ExtraSheet.vue'
import MonitorDrawer from './MonitorDrawer.vue'
import PIcon from './PIcon.vue'

const patch = usePatch()
const { inputs, outputs, cables, findJack, connect, learning, startLearning, stopLearning, addExtra, undo, redo, unplug } = patch
const { routes } = useRoutes()
const { mode, monitorOpen } = useUi()
const { studio, studioState } = useStudio()
const { saveFile, openFile } = usePatchFile()
const router = useRouter()

// ---------- cabling ----------

interface Pending { side: Side; device: string; jack: string; key: string; type: SigType }
const pending = ref<Pending | null>(null)
const selected = ref<string | null>(null)

function onPort(side: Side, device: string, jack: string, phase: 'down' | 'up') {
  const p = pending.value
  if (phase === 'up') {
    // A drag that ends on a jack of the other side.
    if (p && p.side !== side) finish(side, device, jack)
    return
  }
  if (p && p.side !== side) return finish(side, device, jack)
  const key = jackKey(device, jack)
  if (p && p.key === key) {
    pending.value = null
    return
  }
  const j = findJack(device, side, jack)
  selected.value = null
  pending.value = { side, device, jack, key, type: side === 'in' ? j?.type ?? 'value' : 'value' }
}

function finish(side: Side, device: string, jack: string) {
  const p = pending.value!
  pending.value = null
  const from: [string, string] = p.side === 'in' ? [p.device, p.jack] : [device, jack]
  const to: [string, string] = p.side === 'in' ? [device, jack] : [p.device, p.jack]
  void side
  const cable = connect(from, to)
  if (cable) selected.value = cable.id
}

const wired = computed(() => {
  const s = new Set<string>()
  for (const c of cables.value) {
    s.add(jackKey(...c.jacks.in))
    s.add(jackKey(...c.jacks.out))
  }
  return s
})

const chosen = computed(() => cables.value.find((c) => c.id === selected.value) ?? null)
const lit = computed(() => {
  const c = chosen.value
  return c ? new Set([jackKey(...c.jacks.in), jackKey(...c.jacks.out)]) : new Set<string>()
})

function typeOf(cable: SignalRoute & { jacks: NonNullable<SignalRoute['jacks']> }): SigType {
  return findJack(cable.jacks.in[0], 'in', cable.jacks.in[1])?.type ?? 'value'
}

const ends = computed(() => {
  const c = chosen.value
  if (!c || !c.shape) return null
  const fromDevice = inputs.value.find((d) => d.id === c.jacks.in[0])
  const toDevice = outputs.value.find((d) => d.id === c.jacks.out[0])
  const fromJack = fromDevice?.jacks.find((j) => j.id === c.jacks.in[1])
  const toJack = toDevice?.jacks.find((j) => j.id === c.jacks.out[1])
  if (!fromDevice || !toDevice || !fromJack || !toJack) return null
  return { from: { device: fromDevice, jack: fromJack }, to: { device: toDevice, jack: toJack } }
})

function clearAll() {
  pending.value = null
  selected.value = null
}

// ---------- sheets ----------

const picker = ref<Side | null>(null)
const setup = ref<{ side: Side; category?: Category; connection?: Connection; forRecipe?: boolean } | null>(null)
const jackSheet = ref<{ device: Device; side: Side; jack?: Jack } | null>(null)
const extraSheet = ref<{ device: Device; side: Side } | null>(null)
const studioOpen = ref(false)
const recipe = ref<{ recipe: Recipe; chosen: { in?: string; out?: string } } | null>(null)

function choose(c: Category) {
  const side = picker.value!
  picker.value = null
  if (c.id === 'test') {
    addExtra(TEST, 'in')
    return
  }
  if (c.id === 'studio-in' || c.id === 'studio-out') {
    addExtra(STUDIO, side)
    if (side === 'in') startLearning(STUDIO)
    else openTarget(STUDIO)
    return
  }
  setup.value = { side, category: c }
}

function deviceDone(id: string | null) {
  const s = setup.value
  setup.value = null
  if (!id || !s) return
  if (s.forRecipe && recipe.value) {
    recipe.value.chosen[s.side] = id
    return
  }
  if (s.connection) return
  // New devices: straight to what makes them useful.
  if (s.side === 'in') startLearning(id)
  else setTimeout(() => openTarget(id), 50)
}

function openTarget(id: string) {
  const d = outputs.value.find((x) => x.id === id)
  if (d) jackSheet.value = { device: d, side: 'out' }
}

function editDevice(side: Side, d: Device) {
  if (d.connection) setup.value = { side, connection: d.connection }
  else extraSheet.value = { device: d, side }
}

function learn(id: string) {
  if (learning.value?.device === id) stopLearning()
  else startLearning(id)
}

// Listening takes the middle of the board: nothing else open over it.
watch(learning, (l) => {
  if (l) clearAll()
})

const learningDevice = computed(() => inputs.value.find((d) => d.id === learning.value?.device) ?? null)

function openRecipe(r: Recipe) {
  picker.value = null
  recipe.value = { recipe: r, chosen: {} }
}

function recipeSetup(category: string, side: Side) {
  const c = CATEGORIES.find((k) => k.id === category)
  if (c) setup.value = { side, category: c, forRecipe: true }
}

// ---------- board state ----------

const empty = computed(() => !inputs.value.length && !outputs.value.length)
const olderRoutes = computed(() => (routes.value as SignalRoute[]).filter((r) => !r.jacks).length)

function tryIt() {
  patch.makeStarter()
}

// ---------- keys ----------

function typing(e: KeyboardEvent) {
  const t = e.target as HTMLElement | null
  return !!t && (t.tagName === 'INPUT' || t.tagName === 'TEXTAREA' || t.tagName === 'SELECT' || t.isContentEditable)
}

function key(e: KeyboardEvent) {
  if (document.querySelector('.pb-scrim')) return
  if (e.key === 'Escape') {
    if (pending.value || selected.value) clearAll()
    else if (learning.value) stopLearning()
    return
  }
  if (typing(e)) return
  const mod = e.metaKey || e.ctrlKey
  if (mod && e.key.toLowerCase() === 'z') {
    e.preventDefault()
    if (e.shiftKey) redo()
    else undo()
    return
  }
  if ((e.key === 'Delete' || e.key === 'Backspace') && selected.value) {
    unplug(selected.value)
    selected.value = null
  }
}

onMounted(() => window.addEventListener('keydown', key))
onBeforeUnmount(() => window.removeEventListener('keydown', key))
</script>

<template>
  <div class="patch">
    <TopBar @studio="studioOpen = true" @save="saveFile" @open="openFile" />

    <main class="board" :class="{ cabling: !!pending }" @pointerdown.self="clearAll">
      <section class="rail in" aria-label="Inputs">
        <h2>Inputs <small>what sends</small></h2>
        <div class="rail-scroll">
          <DeviceCard
            v-for="d in inputs"
            :key="d.id"
            :device="d"
            side="in"
            :wired="wired"
            :pending="pending"
            :lit="lit"
            @port="(dev, jack, phase) => onPort('in', dev, jack, phase)"
            @learn="learn"
            @edit="(dev) => editDevice('in', dev)"
            @edit-jack="(dev, jack) => (jackSheet = { device: dev, side: 'in', jack })"
          />
        </div>
        <button class="add" @click="picker = 'in'"><PIcon name="plus" :size="16" /> Add input</button>
      </section>

      <section class="canvas" @pointerdown.self="clearAll">
        <ListenPanel v-if="learningDevice" :device="learningDevice" />
        <div v-else-if="!studio" class="hint pb-card">
          <h2>Start the Studio</h2>
          <p>Every signal goes through it. It runs on this computer unless you join one elsewhere.</p>
          <button class="pb-btn primary" @click="studioOpen = true">Set up the Studio</button>
        </div>
        <div v-else-if="empty" class="hint pb-card start">
          <h2>Patch anything to anything</h2>
          <p>Plug in what sends on the left and what listens on the right, then run a cable between them.</p>
          <div class="actions">
            <button class="pb-btn primary" @click="picker = 'in'"><PIcon name="plus" :size="16" /> Add an input</button>
            <button class="pb-btn" @click="picker = 'out'"><PIcon name="plus" :size="16" /> Add an output</button>
          </div>
          <button class="pb-btn quiet" @click="tryIt"><PIcon name="wave" :size="16" /> No gear here? Try it with test signals</button>
        </div>
        <p v-else-if="pending" class="whisper">
          Now click a jack on the {{ pending.side === 'in' ? 'right' : 'left' }}. Escape cancels.
        </p>
        <p v-else-if="!cables.length" class="whisper">
          Click a jack on the left, then one on the right, to run a cable.
        </p>
        <p v-if="studioState.cls === 'bad' && studio" class="trouble" role="alert">
          <PIcon name="power" :size="16" /> The Studio is not running: {{ studioState.text }}
          <button class="pb-btn small" @click="studioOpen = true">Fix it</button>
        </p>
      </section>

      <section class="rail out" aria-label="Outputs">
        <h2>Outputs <small>what receives</small></h2>
        <div class="rail-scroll">
          <DeviceCard
            v-for="d in outputs"
            :key="d.id"
            :device="d"
            side="out"
            :wired="wired"
            :pending="pending"
            :lit="lit"
            @port="(dev, jack, phase) => onPort('out', dev, jack, phase)"
            @add-target="openTarget"
            @edit="(dev) => editDevice('out', dev)"
            @edit-jack="(dev, jack) => (jackSheet = { device: dev, side: 'out', jack })"
          />
        </div>
        <button class="add" @click="picker = 'out'"><PIcon name="plus" :size="16" /> Add output</button>
      </section>

      <CableLayer
        :cables="cables"
        :type-of="typeOf"
        :selected="selected"
        :pending="pending"
        @select="(id) => { pending = null; selected = id }"
      />

      <Inspector
        v-if="chosen && ends"
        :key="chosen.id"
        :cable="chosen as any"
        :from="ends.from"
        :to="ends.to"
        @close="selected = null"
      />
    </main>

    <footer class="bottom" :class="{ pro: mode === 'pro' }">
      <button class="pb-btn small" :class="{ on: monitorOpen }" @click="monitorOpen = !monitorOpen">
        <PIcon name="pulse" :size="15" /> Monitor
      </button>
      <template v-if="mode === 'pro'">
        <button class="pb-btn small quiet" @click="router.push('/pro/routes')"><PIcon name="route" :size="15" /> Routes</button>
        <button class="pb-btn small quiet" @click="router.push('/pro/rules')"><PIcon name="bolt" :size="15" /> Rules</button>
        <button class="pb-btn small quiet" @click="router.push('/pro/access')"><PIcon name="shield" :size="15" /> Access</button>
        <button class="pb-btn small quiet" @click="router.push('/pro/send')"><PIcon name="export" :size="15" /> Send</button>
        <button class="pb-btn small quiet" @click="router.push('/pro/logs')"><PIcon name="list" :size="15" /> Logs</button>
      </template>
      <button v-if="olderRoutes" class="pb-btn small quiet older" @click="mode = 'pro'; router.push('/pro/routes')">
        {{ olderRoutes }} {{ olderRoutes === 1 ? 'route' : 'routes' }} from before also run
      </button>
      <span class="grow" />
      <ul class="legend" aria-label="Cable colors">
        <li v-for="t in SIG_ORDER" :key="t"><span :style="{ background: sigColor(t) }" /><b>{{ SIG_TYPES[t].label }}</b> {{ SIG_TYPES[t].short }}</li>
      </ul>
      <span class="count">{{ cables.length }} {{ cables.length === 1 ? 'cable' : 'cables' }}</span>
    </footer>

    <div v-if="monitorOpen" class="monitor"><MonitorDrawer /></div>

    <AddPicker v-if="picker" :side="picker" @choose="choose" @recipe="openRecipe" @close="picker = null" />
    <DeviceSheet
      v-if="setup"
      :side="setup.side"
      :category="setup.category"
      :connection="setup.connection"
      @done="deviceDone"
      @close="setup = null"
    />
    <JackSheet v-if="jackSheet" :device="jackSheet.device" :side="jackSheet.side" :jack="jackSheet.jack" @close="jackSheet = null" />
    <ExtraSheet v-if="extraSheet" :device="extraSheet.device" :side="extraSheet.side" @close="extraSheet = null" />
    <StudioSheet v-if="studioOpen" @close="studioOpen = false" />
    <RecipeSheet
      v-if="recipe && !setup"
      :recipe="recipe.recipe"
      :chosen="recipe.chosen"
      @setup="recipeSetup"
      @close="recipe = null"
    />
  </div>
</template>

<style scoped>
.patch { height: 100vh; display: flex; flex-direction: column; background: var(--paper); color: var(--ink); overflow: hidden; }
.board {
  position: relative;
  flex: 1;
  min-height: 0;
  display: grid;
  grid-template-columns: minmax(250px, 300px) 1fr minmax(250px, 300px);
  background:
    radial-gradient(circle, var(--rule) 1.1px, transparent 1.3px) 0 0 / 22px 22px,
    var(--paper);
}
.board.cabling { cursor: crosshair; }
.rail { position: relative; display: flex; flex-direction: column; min-height: 0; background: var(--paper-worn); z-index: 1; }
.rail.in { border-right: 1.5px solid var(--rule); }
.rail.out { border-left: 1.5px solid var(--rule); z-index: 1; }
.rail h2 { padding: var(--sp4) var(--sp4) var(--sp2); font: 600 18px/1 var(--font-display); }
.rail h2 small { margin-left: 6px; font: 600 12px/1 var(--font-body); color: var(--pencil); }
.rail-scroll { flex: 1; min-height: 0; overflow-y: auto; overflow-x: visible; padding: var(--sp2) var(--sp4) var(--sp4); display: flex; flex-direction: column; gap: var(--sp3); }
.rail.in .rail-scroll { padding-right: var(--sp5); }
.rail.out .rail-scroll { padding-left: var(--sp5); }
.add {
  margin: 0 var(--sp4) var(--sp4);
  height: 44px;
  display: flex; align-items: center; justify-content: center; gap: var(--sp2);
  border: 1.5px dashed var(--dust); border-radius: var(--r-card);
  background: transparent; color: var(--graphite);
  font: 700 14px/1 var(--font-body); cursor: pointer;
}
.add:hover { border-color: var(--verdigris); color: var(--verdigris); background: var(--leaf); }

.canvas { position: relative; display: flex; flex-direction: column; align-items: center; justify-content: center; padding: var(--sp5); min-width: 0; min-height: 0; z-index: 3; pointer-events: none; }
.canvas > * { pointer-events: auto; }
.hint { max-width: 460px; padding: var(--sp5); text-align: center; display: flex; flex-direction: column; align-items: center; gap: var(--sp3); }
.hint h2 { font: 600 24px/1.15 var(--font-display); }
.hint p { color: var(--graphite); font: 500 15px/1.5 var(--font-body); }
.actions { display: flex; gap: var(--sp2); }
.whisper { padding: var(--sp2) var(--sp4); border-radius: 20px; background: var(--leaf); border: 1.5px solid var(--rule); color: var(--graphite); font: 600 14px/1.3 var(--font-body); box-shadow: var(--block-lo); }
.trouble { position: absolute; top: var(--sp4); display: flex; align-items: center; gap: var(--sp2); padding: var(--sp2) var(--sp3); border-radius: var(--r-ctl); background: var(--ember-wash); color: var(--ember); border: 1.5px solid var(--ember-rule); font: 700 13px/1.3 var(--font-body); }

.bottom { display: flex; align-items: center; gap: var(--sp2); height: 46px; padding: 0 var(--sp4); border-top: 1.5px solid var(--rule); background: var(--paper); flex: none; }
.bottom .pb-btn.on { background: var(--verdigris-wash); border-color: var(--verdigris); color: var(--verdigris); }
.older { color: var(--amber); }
.grow { flex: 1; }
.legend { display: flex; gap: var(--sp3); list-style: none; font: 500 12px/1 var(--font-body); color: var(--pencil); }
.legend li { display: flex; align-items: center; gap: 5px; white-space: nowrap; }
.legend span { width: 9px; height: 9px; border-radius: 50%; }
.legend b { color: var(--ink); font-weight: 700; }
.count { padding-left: var(--sp3); border-left: 1.5px solid var(--rule); color: var(--pencil); font: 500 12px/1 var(--font-code); white-space: nowrap; }
.monitor { height: 38vh; border-top: 1.5px solid var(--rule); flex: none; }

@media (max-width: 1180px) {
  .legend li { font-size: 0; gap: 0; }
  .legend b { font-size: 12px; margin-left: 4px; }
}
/* The Pro tools need the room; the jacks keep their colours. */
@media (max-width: 1060px) {
  .bottom.pro .legend { display: none; }
}
</style>
