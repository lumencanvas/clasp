<script setup lang="ts">
// Everything moving through the Studio now: one row per address, newest
// first, redrawn four times a second whatever the traffic.
import { computed, onBeforeUnmount, onMounted, ref, shallowRef } from 'vue'
import { useMonitor } from '../../composables/useMonitor'
import { usePatch } from '../../composables/usePatch'
import { useUi } from '../../composables/useUi'
import { readout } from '../../lib/readout'
import { guessType, SIG_TYPES, sigColor, type SigType } from '../../lib/signal-types'

const { signals, paused, togglePause } = useMonitor()
const { inputs, outputs } = usePatch()
const { mode } = useUi()

interface Row { address: string; protocol: string; value: any; at: number; count: number; type: SigType }
const rows = shallowRef<Row[]>([])
const filter = ref('')
let timer: ReturnType<typeof setInterval> | null = null

const names = computed(() => {
  const m = new Map<string, string>()
  for (const d of [...inputs.value, ...outputs.value]) {
    for (const j of d.jacks) if (j.endpoint.address && !j.endpoint.address.includes('*')) m.set(j.endpoint.address, `${d.name}, ${j.name}`)
  }
  return m
})

function refresh() {
  if (paused.value) return
  const now = Date.now()
  const by = new Map<string, Row>()
  for (const s of signals.value as any[]) {
    const address = s.address || '/'
    const key = `${s.protocol}|${address}`
    const row = by.get(key)
    const recent = now - (s.timestamp ?? now) < 1000 ? 1 : 0
    if (row) {
      row.count += recent
      continue
    }
    by.set(key, {
      address,
      protocol: s.protocol ?? 'clasp',
      value: s.value,
      at: s.timestamp ?? now,
      count: recent,
      type: guessType(s.protocol, address, s.value),
    })
  }
  const f = filter.value.trim().toLowerCase()
  rows.value = [...by.values()]
    .filter((r) => !f || r.address.toLowerCase().includes(f) || (names.value.get(r.address) ?? '').toLowerCase().includes(f))
    .slice(0, 120)
}

onMounted(() => {
  refresh()
  timer = setInterval(refresh, 250)
})
onBeforeUnmount(() => {
  if (timer) clearInterval(timer)
})

function ago(at: number) {
  const s = Math.round((Date.now() - at) / 1000)
  return s < 1 ? 'now' : s < 60 ? `${s}s ago` : `${Math.round(s / 60)}m ago`
}
</script>

<template>
  <section class="drawer" aria-label="Monitor">
    <header>
      <h2>Monitor</h2>
      <p>everything moving through the Studio right now</p>
      <span class="grow" />
      <input v-model="filter" class="pb-input" placeholder="filter" aria-label="Filter" @input="refresh" />
      <button class="pb-btn small" @click="togglePause">{{ paused ? 'Resume' : 'Pause' }}</button>
    </header>
    <div class="table">
      <table>
        <thead>
          <tr><th>Signal</th><th>Type</th><th v-if="mode === 'pro'">From</th><th>Address</th><th class="num">Value</th><th class="num">Rate</th></tr>
        </thead>
        <tbody>
          <tr v-for="r in rows" :key="r.protocol + r.address">
            <td class="name">{{ names.get(r.address) ?? r.address.split('/').filter(Boolean).slice(-2).join(' ') }}</td>
            <td><span class="sw" :style="{ background: sigColor(r.type) }" />{{ SIG_TYPES[r.type].label }}</td>
            <td v-if="mode === 'pro'" class="dim">{{ r.protocol }}</td>
            <td class="addr">{{ r.address }}</td>
            <td class="num">{{ readout(r.value) }}</td>
            <td class="num dim">{{ r.count ? `${r.count}/s` : ago(r.at) }}</td>
          </tr>
          <tr v-if="!rows.length"><td colspan="6" class="empty">Quiet. Move something on an input.</td></tr>
        </tbody>
      </table>
    </div>
  </section>
</template>

<style scoped>
.drawer { height: 100%; display: flex; flex-direction: column; background: var(--leaf); }
header { display: flex; align-items: center; gap: var(--sp3); padding: var(--sp3) var(--sp4); border-bottom: 1.5px solid var(--rule); }
h2 { font: 600 17px/1 var(--font-display); }
header p { color: var(--pencil); font: 500 13px/1 var(--font-body); }
.grow { flex: 1; }
header .pb-input { width: 180px; height: 30px; }
.table { flex: 1; overflow: auto; padding: 0 var(--sp4); }
table { width: 100%; border-collapse: collapse; }
th { position: sticky; top: 0; background: var(--leaf); text-align: left; padding: var(--sp2) var(--sp2); font: 600 11px/1 var(--font-code); letter-spacing: .06em; text-transform: uppercase; color: var(--pencil); border-bottom: 1.5px solid var(--rule); }
td { padding: 7px var(--sp2); border-bottom: 1px solid var(--seam); font: 600 13px/1.2 var(--font-body); white-space: nowrap; }
.name { max-width: 260px; overflow: hidden; text-overflow: ellipsis; }
.addr { font: 500 12px/1.2 var(--font-code); color: var(--graphite); max-width: 340px; overflow: hidden; text-overflow: ellipsis; }
.num { text-align: right; font-family: var(--font-code); font-variant-numeric: tabular-nums; }
.dim { color: var(--pencil); }
.sw { display: inline-block; width: 8px; height: 8px; border-radius: 2px; margin-right: 6px; }
.empty { text-align: center; color: var(--pencil); padding: var(--sp5); }
</style>
