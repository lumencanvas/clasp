<script setup lang="ts">
// Find a page, a client, an address or a setting. Opens with "/" or
// Ctrl+K (Cmd+K on a Mac). Arrow keys move, Enter opens, Escape closes.
import { computed, nextTick, onBeforeUnmount, onMounted, ref, shallowRef, watch } from 'vue'
import { useRouter } from 'vue-router'
import { api, type Param, type Session } from '../lib/api'
import { value } from '../lib/format'
import { pages } from '../lib/nav'
import { app } from '../lib/session'

interface Hit { kind: string; label: string; detail: string; to: string }

const router = useRouter()
const open = ref(false)
const text = ref('')
const at = ref(0)
const input = ref<HTMLInputElement | null>(null)
const sessions = shallowRef<Session[]>([])
const params = shallowRef<Param[]>([])
let lookup = 0

function show() {
  open.value = true
  text.value = ''
  at.value = 0
  api.get<Session[]>('/sessions').then((s) => { sessions.value = s }).catch(() => undefined)
  nextTick(() => input.value?.focus())
}

function hide() { open.value = false }

function onKey(e: KeyboardEvent) {
  const typing = e.target instanceof HTMLElement && /^(INPUT|TEXTAREA|SELECT)$/.test(e.target.tagName)
  if ((e.key === 'k' && (e.metaKey || e.ctrlKey)) || (e.key === '/' && !typing && !open.value)) {
    e.preventDefault()
    show()
  }
}

onMounted(() => window.addEventListener('keydown', onKey))
onBeforeUnmount(() => window.removeEventListener('keydown', onKey))

// Addresses come from the server: only when the text looks like one.
watch(text, (q) => {
  at.value = 0
  const mine = ++lookup
  if (!q.startsWith('/')) { params.value = []; return }
  // Everything under the last full segment that starts with the text, so
  // "/lum" finds "/lumen/...".
  const parent = q.slice(0, q.lastIndexOf('/') + 1)
  api.get<{ params: Param[] }>(`/params?pattern=${encodeURIComponent(`${parent}**`)}&starts_with=${encodeURIComponent(q)}&limit=8`)
    .then((body) => { if (mine === lookup) params.value = body.params })
    .catch(() => { if (mine === lookup) params.value = [] })
})

const hits = computed<Hit[]>(() => {
  const q = text.value.trim().toLowerCase()
  // Hyphens count as spaces, so "allowed host" finds --console-allowed-host.
  const words = (t: string) => t.toLowerCase().replace(/[-_]+/g, ' ').trim()
  const match = (...fields: (string | null | undefined)[]) =>
    !q || fields.some((f) => f != null && (f.toLowerCase().includes(q) || words(f).includes(words(q))))
  const out: Hit[] = []
  for (const p of pages()) {
    if (match(p.label, p.words)) out.push({ kind: 'Page', label: p.label, detail: p.to, to: p.to })
  }
  if (q) {
    for (const s of sessions.value.filter((s) => !s.internal && match(s.name, s.subject, s.id)).slice(0, 6)) {
      out.push({ kind: 'Client', label: s.name || s.id, detail: s.transport ?? '', to: `/clients?id=${encodeURIComponent(s.id)}` })
    }
    for (const p of params.value) {
      out.push({ kind: 'Address', label: p.address, detail: value(p.value, 40), to: `/addresses?at=${encodeURIComponent(p.address)}` })
    }
    for (const s of (app.host?.settings ?? []).filter((s) => match(s.label, s.flag)).slice(0, 6)) {
      out.push({ kind: 'Setting', label: s.label, detail: `${s.flag} ${s.value}`, to: `/settings?flag=${encodeURIComponent(s.flag)}` })
    }
  }
  return out.slice(0, 24)
})

function go(hit: Hit | undefined) {
  if (!hit) return
  hide()
  router.push(hit.to)
}

function move(by: number) {
  const n = hits.value.length
  if (n) at.value = (at.value + by + n) % n
}

defineExpose({ show })
</script>

<template>
  <button class="btn find" aria-label="Search the console" @click="show">
    <svg width="16" height="16" viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.8" aria-hidden="true"><path d="M8.5 3a5.5 5.5 0 1 0 0 11 5.5 5.5 0 0 0 0-11zM12.5 12.5 17 17" /></svg>
    <span class="dim" style="text-transform: none; letter-spacing: 0; font-weight: 500">Find a client, address or setting</span>
    <kbd>/</kbd>
  </button>
  <div v-if="open" class="veil" @click.self="hide">
    <div class="box" role="dialog" aria-modal="true" aria-label="Search">
      <input
        ref="input"
        v-model="text"
        class="in"
        role="combobox"
        aria-expanded="true"
        aria-controls="palette-hits"
        :aria-activedescendant="hits.length ? `hit-${at}` : undefined"
        placeholder="A page, a client's name, an address starting with /, a setting"
        @keydown.down.prevent="move(1)"
        @keydown.up.prevent="move(-1)"
        @keydown.enter.prevent="go(hits[at])"
        @keydown.esc.prevent="hide"
      />
      <ul id="palette-hits" role="listbox" class="hits">
        <li
          v-for="(h, i) in hits"
          :id="`hit-${i}`"
          :key="h.kind + h.to"
          role="option"
          :aria-selected="i === at"
          @mousemove="at = i"
          @click="go(h)"
        >
          <span class="lbl kind">{{ h.kind }}</span>
          <span class="label">{{ h.label }}</span>
          <span class="m dim detail">{{ h.detail }}</span>
        </li>
        <li v-if="!hits.length" class="none dim">Nothing matches. Addresses start with a slash.</li>
      </ul>
    </div>
  </div>
</template>

<style scoped>
.find { flex: 1 1 280px; max-width: 520px; justify-content: flex-start; }
kbd { margin-left: auto; font: 600 11px 'JetBrains Mono', monospace; border: 1.5px solid var(--line); padding: 1px 6px; }
.veil { position: fixed; inset: 0; background: rgb(0 0 0 / .35); z-index: 50; display: flex; justify-content: center; align-items: flex-start; padding-top: 12vh; }
.box { width: min(640px, 92vw); background: var(--card); border: 1.5px solid var(--line); box-shadow: 6px 6px 0 var(--sh); }
.box .in { border: 0; border-bottom: 1.5px solid var(--line); min-height: 52px; font-size: 14px; }
.hits { list-style: none; margin: 0; padding: 6px 0; max-height: 50vh; overflow-y: auto; }
.hits li { display: grid; grid-template-columns: 76px 1fr auto; gap: 10px; align-items: center; padding: 8px 14px; cursor: pointer; }
.hits li[aria-selected='true'] { background: var(--tealbg); }
.label { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.detail { font-size: 12px; max-width: 220px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.none { padding: 14px; cursor: default; }
</style>
