<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { useUi } from '../../composables/useUi'
import { useStudio } from '../../composables/useStudio'
import { useMonitor } from '../../composables/useMonitor'
import { usePatch } from '../../composables/usePatch'
import PIcon from './PIcon.vue'

const emit = defineEmits<{ studio: []; save: []; open: [] }>()

const { mode, skin } = useUi()
const { studio, studioState } = useStudio()
const { signalRate } = useMonitor()
const { undo, redo, canUndo, canRedo } = usePatch()
const route = useRoute()
const router = useRouter()

const mac = navigator.userAgent.includes('Mac')
const bars = ref<number[]>(Array(18).fill(0))
let timer: ReturnType<typeof setInterval> | null = null
onMounted(() => {
  timer = setInterval(() => {
    bars.value = [...bars.value.slice(1), signalRate.value]
  }, 1000)
})
onBeforeUnmount(() => {
  if (timer) clearInterval(timer)
})

function height(v: number) {
  const top = Math.max(10, ...bars.value)
  return 3 + (v / top) * 19
}

const onBoard = () => route.path === '/'
</script>

<template>
  <header class="top" :class="{ mac }">
    <button class="mark" title="The patchbay" @click="router.push('/')">
      <span class="word">CLASP <b>Bridge<i>.</i></b></span>
      <span class="tag">patch anything to anything</span>
    </button>

    <button class="studio pb-card" :title="studio?.error ? `Studio settings. ${studio.error}` : 'Studio settings'" @click="emit('studio')">
      <span class="pb-dot" :class="studioState.cls" />
      <span class="who">
        <b>{{ studio?.name ?? 'No Studio yet' }}</b>
        <!-- The reason a Studio stopped is in the banner under the bar. -->
        <small>{{ studio ? `Studio, ${studio.error ? 'not running' : studioState.text.toLowerCase()}` : 'set one up' }}</small>
      </span>
    </button>

    <span class="grow" />

    <div class="meter" :title="`${signalRate} signals a second`" aria-hidden="true">
      <span v-for="(b, i) in bars" :key="i" :style="{ height: height(b) + 'px' }" />
    </div>
    <div class="rate"><b>{{ signalRate }}</b><small>signals / s</small></div>

    <template v-if="onBoard()">
      <button class="pb-icon" :disabled="!canUndo" aria-label="Undo" title="Undo (Cmd Z)" @click="undo"><PIcon name="undo" /></button>
      <button class="pb-icon" :disabled="!canRedo" aria-label="Redo" title="Redo (Shift Cmd Z)" @click="redo"><PIcon name="redo" /></button>
    </template>

    <div class="pb-seg" role="radiogroup" aria-label="How much to show">
      <button role="radio" :aria-checked="mode === 'simple'" :class="{ on: mode === 'simple' }" @click="mode = 'simple'">Simple</button>
      <button role="radio" :aria-checked="mode === 'pro'" :class="{ on: mode === 'pro' }" @click="mode = 'pro'">Pro</button>
    </div>

    <button
      class="pb-icon"
      :aria-label="skin === 'pegboard' ? 'Switch to the night skin' : 'Switch to the day skin'"
      :title="skin === 'pegboard' ? 'Workbench (night)' : 'Pegboard (day)'"
      @click="skin = skin === 'pegboard' ? 'workbench' : 'pegboard'"
    >
      <PIcon :name="skin === 'pegboard' ? 'moon' : 'sun'" />
    </button>
    <button class="pb-icon" aria-label="Open a patch file" title="Open a patch file" @click="emit('open')"><PIcon name="open" /></button>
    <button class="pb-icon" aria-label="Save a patch file" title="Save a patch file" @click="emit('save')"><PIcon name="save" /></button>
  </header>
</template>

<style scoped>
.top {
  display: flex;
  align-items: center;
  gap: var(--sp2);
  height: 64px;
  padding: 0 var(--sp4);
  border-bottom: 1.5px solid var(--rule);
  background: var(--paper);
  -webkit-app-region: drag;
  flex: none;
}
.top.mac { padding-left: 84px; }
.top button, .top .pb-seg { -webkit-app-region: no-drag; }
.mark { display: flex; flex-direction: column; align-items: flex-start; border: 0; background: none; color: var(--ink); cursor: pointer; padding: 0 var(--sp2) 0 0; }
.word { font: 500 13px/1 var(--font-display); letter-spacing: .04em; color: var(--graphite); }
.word b { font: 600 22px/1 var(--font-display); letter-spacing: 0; color: var(--ink); }
.word i { font-style: normal; color: var(--verdigris); }
.tag { font: 600 11px/1.4 var(--font-body); color: var(--pencil); }
.studio {
  display: flex; align-items: center; gap: var(--sp2);
  height: 44px; padding: 0 var(--sp3);
  color: var(--ink); cursor: pointer; text-align: left;
}
.studio:hover { border-color: var(--verdigris); }
.who { display: flex; flex-direction: column; }
.who b { font: 600 14px/1.2 var(--font-display); max-width: 180px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.who small { font: 600 11px/1.2 var(--font-body); color: var(--pencil); }
.grow { flex: 1; }
.meter { display: flex; align-items: flex-end; gap: 2px; height: 24px; }
.meter span { width: 3px; border-radius: 2px; background: var(--verdigris); transition: height .3s; }
.rate { display: flex; flex-direction: column; margin-right: var(--sp3); min-width: 54px; }
.rate b { font: 600 17px/1 var(--font-display); }
.rate small { font: 600 10px/1.3 var(--font-body); color: var(--pencil); }
.pb-seg { margin: 0 var(--sp2); }
.tag, .who small { white-space: nowrap; }
@media (max-width: 1000px) {
  .tag { display: none; }
}
</style>
