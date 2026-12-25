<script setup lang="ts">
// Pro pages: the tools behind the patchbay, under the same top bar.
import { ref } from 'vue'
import { useRouter } from 'vue-router'
import TopBar from './TopBar.vue'
import StudioSheet from './StudioSheet.vue'
import ExportModal from '../modals/ExportModal.vue'
import PIcon from './PIcon.vue'
import { usePatchFile } from '../../composables/usePatchFile'

const router = useRouter()
const { saveFile, openFile } = usePatchFile()
const studioOpen = ref(false)
const exportRef = ref<InstanceType<typeof ExportModal> | null>(null)

const PAGES = [
  { path: '/pro/routes', icon: 'route', label: 'Routes', hint: 'signal routes beyond the cables' },
  { path: '/pro/rules', icon: 'bolt', label: 'Rules', hint: 'when this, do that, on the Studio' },
  { path: '/pro/access', icon: 'shield', label: 'Access', hint: 'who may read and write what' },
  { path: '/pro/send', icon: 'export', label: 'Send', hint: 'send a test signal, check health' },
  { path: '/pro/monitor', icon: 'pulse', label: 'Monitor', hint: 'every message, in order' },
  { path: '/pro/logs', icon: 'list', label: 'Logs', hint: 'what the engine said' },
  { path: '/pro/data', icon: 'db', label: 'DefraDB', hint: 'snapshots for a team, the journal' },
]
</script>

<template>
  <div class="pro">
    <TopBar @studio="studioOpen = true" @save="saveFile" @open="openFile" />
    <div class="frame">
      <nav aria-label="Pro tools">
        <button class="back" @click="router.push('/')"><PIcon name="back" :size="16" /> Patchbay</button>
        <router-link v-for="p in PAGES" :key="p.path" :to="p.path" class="item">
          <PIcon :name="p.icon" :size="17" />
          <span><b>{{ p.label }}</b><small>{{ p.hint }}</small></span>
        </router-link>
        <button class="item" @click="exportRef?.open()">
          <PIcon name="code" :size="17" />
          <span><b>Export</b><small>run this setup from a command line</small></span>
        </button>
      </nav>
      <main class="page"><router-view /></main>
    </div>
    <StudioSheet v-if="studioOpen" @close="studioOpen = false" />
    <ExportModal ref="exportRef" />
  </div>
</template>

<style scoped>
.pro { height: 100vh; display: flex; flex-direction: column; background: var(--paper); color: var(--ink); }
.frame { flex: 1; min-height: 0; display: grid; grid-template-columns: 240px 1fr; }
nav { display: flex; flex-direction: column; gap: 2px; padding: var(--sp3); border-right: 1.5px solid var(--rule); background: var(--paper-worn); overflow: auto; }
.back { display: flex; align-items: center; gap: var(--sp2); height: 36px; margin-bottom: var(--sp3); padding: 0 var(--sp3); border: 1.5px solid var(--rule); border-radius: var(--r-ctl); background: var(--leaf); color: var(--ink); font: 700 13px/1 var(--font-body); cursor: pointer; box-shadow: var(--block-lo); }
.item { display: flex; align-items: flex-start; gap: var(--sp3); padding: var(--sp2) var(--sp3); border: 0; border-radius: var(--r-ctl); background: none; color: var(--graphite); text-decoration: none; text-align: left; cursor: pointer; font: inherit; }
.item svg { margin-top: 2px; flex: none; }
.item span { display: flex; flex-direction: column; }
.item b { color: var(--ink); font: 700 14px/1.3 var(--font-body); }
.item small { font: 500 12px/1.3 var(--font-body); color: var(--pencil); }
.item:hover { background: var(--leaf); }
.item.router-link-active { background: var(--verdigris-wash); color: var(--verdigris); }
.page { min-width: 0; overflow: auto; }
/* In a short window the menu scrolls rather than squeezing its items. */
.back, .item { flex: none; }
@media (max-width: 1000px) {
  .frame { grid-template-columns: 180px 1fr; }
  .item small { display: none; }
}
</style>
