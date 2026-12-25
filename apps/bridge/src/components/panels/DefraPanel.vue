<script setup lang="ts">
// DefraDB: keep snapshots of the whole setup in a DefraDB node, open them
// on any Bridge whose node is peered with it, and keep the Studio's
// journal there.
import { computed, onMounted, ref } from 'vue'
import { useDefra } from '../../composables/useDefra'
import { useStudio } from '../../composables/useStudio'
import { useNotifications } from '../../composables/useNotifications'

const { url, owner, state, problem, snapshots, setUrl, setOwner, check, save, open } = useDefra()
const { studio, reconfigure } = useStudio()
const { notify } = useNotifications()

const address = ref(url.value)
const name = ref('')
const note = ref('')
const saving = ref(false)
const take = ref({ rules: true, access: true })
const busy = ref(false)

const journalHere = computed(
  () => !!studio.value?.journalEnabled && studio.value?.journalBackend === 'defra' && studio.value?.defraUrl === url.value
)

function connect() {
  setUrl(address.value)
  check()
}

async function saveNow() {
  saving.value = true
  if (await save(name.value, note.value)) {
    name.value = ''
    note.value = ''
  }
  saving.value = false
}

async function journal(on: boolean) {
  busy.value = true
  const ok = await reconfigure(on ? { journalEnabled: true, journalBackend: 'defra', defraUrl: url.value } : { journalEnabled: false })
  busy.value = false
  if (ok) notify(on ? "The Studio's journal is kept in this node" : 'The Studio keeps no journal', 'success')
}

function when(secs: number) {
  return secs ? new Date(secs * 1000).toLocaleString() : ''
}

onMounted(() => {
  if (url.value) check()
})
</script>

<template>
  <div class="pp">
    <header class="pp-head">
      <div>
        <h1>DefraDB</h1>
        <p>
          Keep snapshots of this setup in a DefraDB node. Nodes peered with each other share them, so a
          teammate's Bridge lists yours and opens them. The Studio can keep its journal of every change there too.
        </p>
      </div>
    </header>

    <section class="pp-panel">
      <header><h2>The node</h2><small>DefraDB 1.x, its HTTP address</small></header>
      <form class="add" @submit.prevent="connect">
        <input v-model="address" class="pb-input" placeholder="http://localhost:9181" spellcheck="false" aria-label="Node address" />
        <button class="pb-btn">{{ state === 'checking' ? 'Checking' : 'Connect' }}</button>
      </form>
      <p class="state" :class="state" role="status">
        <template v-if="state === 'ok'">Connected to {{ url }}.</template>
        <template v-else-if="state === 'down'">No answer from {{ url }}: {{ problem }}. Is the node running?</template>
        <template v-else-if="state === 'checking'">Checking {{ url }}...</template>
        <template v-else>Not checked yet.</template>
      </p>
      <label class="pp-field who">
        <span>Your name on snapshots</span>
        <input class="pb-input" :value="owner" placeholder="optional" @input="setOwner(($event.target as HTMLInputElement).value)" />
      </label>
    </section>

    <section class="pp-panel" :class="{ dim: state !== 'ok' }">
      <header><h2>Save a snapshot</h2><small>the patch, rules and access; no passwords or codes</small></header>
      <form class="pp-grid" @submit.prevent="saveNow">
        <label class="pp-field"><span>Name</span><input v-model="name" class="pb-input" placeholder="Friday show" :disabled="state !== 'ok'" /></label>
        <label class="pp-field"><span>Note</span><input v-model="note" class="pb-input" placeholder="optional" :disabled="state !== 'ok'" /></label>
        <button class="pb-btn primary save" :disabled="state !== 'ok' || saving">{{ saving ? 'Saving' : 'Save the snapshot' }}</button>
      </form>
    </section>

    <section class="pp-panel" :class="{ dim: state !== 'ok' }">
      <header><h2>Snapshots on the node</h2><small>newest first</small></header>
      <div class="takes">
        <span>Opening one also takes its</span>
        <label class="pp-check"><input v-model="take.rules" type="checkbox" /> rules</label>
        <label class="pp-check"><input v-model="take.access" type="checkbox" /> access settings</label>
      </div>
      <p v-if="!snapshots.length" class="pp-empty">{{ state === 'ok' ? 'None yet. Save one above.' : 'Connect to a node to see its snapshots.' }}</p>
      <div v-for="s in snapshots" :key="s._docID" class="pp-row snap">
        <div class="what">
          <b>{{ s.name }}</b>
          <span>{{ when(s.createdAt) }}{{ s.owner ? ` · ${s.owner}` : '' }}{{ s.note ? ` · ${s.note}` : '' }}</span>
        </div>
        <button class="pb-btn small" @click="open(s.patchId, take)">Open</button>
      </div>
    </section>

    <section class="pp-panel" :class="{ dim: state !== 'ok' || studio?.isRemote }">
      <header><h2>The Studio's journal</h2><small>every change, kept in the node</small></header>
      <p>The journal lets apps catch up on what they missed, and keeps a record of the show. Every value change is written to the node: with fast streams, such as a lighting desk, it falls behind and the Studio skips entries rather than slow down.</p>
      <div class="row">
        <span class="now">{{ journalHere ? 'Kept in this node.' : studio?.journalEnabled ? 'Kept elsewhere.' : 'Off.' }}</span>
        <button v-if="!journalHere" class="pb-btn small" :disabled="busy || state !== 'ok' || studio?.isRemote" @click="journal(true)">Keep it here</button>
        <button v-else class="pb-btn small quiet" :disabled="busy" @click="journal(false)">Turn it off</button>
      </div>
    </section>
  </div>
</template>

<style scoped>
.add { display: flex; gap: var(--sp2); }
.add .pb-input { flex: 1; }
.state { margin: var(--sp3) 0; font: 600 13px/1.4 var(--font-body); color: var(--graphite); }
.state.ok { color: var(--verdigris); }
.state.down { color: var(--ember); }
.who { max-width: 320px; }
.save { align-self: end; }
.dim { opacity: .6; }
.takes { display: flex; flex-wrap: wrap; align-items: center; gap: var(--sp3); margin-bottom: var(--sp3); font: 600 13px/1 var(--font-body); color: var(--graphite); }
.snap { gap: var(--sp3); }
.what { flex: 1; display: flex; flex-direction: column; gap: 2px; min-width: 0; }
.what b { font: 700 14px/1.3 var(--font-body); }
.what span { font: 500 12px/1.4 var(--font-body); color: var(--pencil); }
.row { display: flex; align-items: center; gap: var(--sp3); }
.now { flex: 1; font: 600 13px/1.4 var(--font-body); }
</style>
