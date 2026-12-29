<script setup lang="ts">
// Messages in and out a second over the chosen window: two lines on one
// axis, a crosshair that snaps to the nearest sample, and the same numbers
// as a table for anyone who would rather read them.
import { computed, ref } from 'vue'
import type { Sample } from '../lib/api'
import { rate } from '../lib/format'

const props = defineProps<{ samples: Sample[]; label: string }>()

const W = 720
const H = 180
const PAD = { l: 52, r: 12, t: 10, b: 22 }
const series = [
  { key: 'frames_in' as const, name: 'In', color: 'var(--s1)' },
  { key: 'frames_out' as const, name: 'Out', color: 'var(--s2)' },
]

const top = computed(() => {
  const max = Math.max(1, ...props.samples.flatMap((s) => [s.frames_in, s.frames_out]))
  // A round number above the highest point, so the axis reads cleanly.
  const step = 10 ** Math.floor(Math.log10(max))
  return Math.ceil(max / step) * step
})
const x = (i: number) => PAD.l + (props.samples.length < 2 ? 0 : (i / (props.samples.length - 1)) * (W - PAD.l - PAD.r))
const y = (v: number) => PAD.t + (1 - v / top.value) * (H - PAD.t - PAD.b)
const paths = computed(() =>
  series.map((s) => ({
    ...s,
    d: props.samples.map((p, i) => `${i ? 'L' : 'M'}${x(i).toFixed(1)},${y(p[s.key]).toFixed(1)}`).join(' '),
  })),
)
// Over more than a day the day goes with the time, or both ends could read
// the same.
const long = computed(() => props.samples.length > 1 && props.samples[props.samples.length - 1].at - props.samples[0].at > 20 * 3600)
const time = (at: number) =>
  new Date(at * 1000).toLocaleString([], long.value ? { weekday: 'short', hour: '2-digit', minute: '2-digit' } : { hour: '2-digit', minute: '2-digit' })
const ends = computed(() => (props.samples.length ? [time(props.samples[0].at), time(props.samples[props.samples.length - 1].at)] : []))

const hover = ref<number | null>(null)
function move(e: PointerEvent) {
  const box = (e.currentTarget as SVGElement).getBoundingClientRect()
  const px = ((e.clientX - box.left) / box.width) * W
  const n = props.samples.length
  if (n < 2) return
  const i = Math.round(((px - PAD.l) / (W - PAD.l - PAD.r)) * (n - 1))
  hover.value = Math.max(0, Math.min(n - 1, i))
}
function key(e: KeyboardEvent) {
  const n = props.samples.length
  if (!n) return
  if (e.key === 'ArrowLeft') hover.value = Math.max(0, (hover.value ?? n) - 1)
  else if (e.key === 'ArrowRight') hover.value = Math.min(n - 1, (hover.value ?? -1) + 1)
  else return
  e.preventDefault()
}
const at = computed(() => (hover.value === null ? null : props.samples[hover.value]))
const table = ref(false)
</script>

<template>
  <div class="stack" style="gap: 8px">
    <div class="row" style="justify-content: space-between">
      <div class="row legend" aria-hidden="true">
        <span v-for="s in series" :key="s.key" class="row" style="gap: 6px"><i :style="{ background: s.color }" />{{ s.name }}</span>
      </div>
      <button class="btn" type="button" :aria-pressed="table" @click="table = !table">{{ table ? 'Show chart' : 'Show as table' }}</button>
    </div>
    <div v-if="!table" class="plot">
      <svg
        :viewBox="`0 0 ${W} ${H}`"
        preserveAspectRatio="none"
        role="img"
        :aria-label="label"
        tabindex="0"
        @pointermove="move"
        @pointerleave="hover = null"
        @keydown="key"
        @blur="hover = null"
      >
        <line :x1="PAD.l" :x2="W - PAD.r" :y1="y(0)" :y2="y(0)" stroke="var(--line)" stroke-width="1.5" vector-effect="non-scaling-stroke" />
        <line :x1="PAD.l" :x2="W - PAD.r" :y1="y(top / 2)" :y2="y(top / 2)" stroke="var(--hair)" stroke-width="1" vector-effect="non-scaling-stroke" />
        <line :x1="PAD.l" :x2="W - PAD.r" :y1="y(top)" :y2="y(top)" stroke="var(--hair)" stroke-width="1" vector-effect="non-scaling-stroke" />
        <path v-for="p in paths" :key="p.key" :d="p.d" fill="none" :stroke="p.color" stroke-width="2" stroke-linejoin="round" vector-effect="non-scaling-stroke" />
        <line v-if="hover !== null" :x1="x(hover)" :x2="x(hover)" :y1="PAD.t" :y2="y(0)" stroke="var(--ink)" stroke-width="1" vector-effect="non-scaling-stroke" />
      </svg>
      <span class="ax" :style="{ top: '0px' }">{{ rate(top) }}</span>
      <span class="ax" :style="{ top: `${(y(top / 2) / H) * 100}%` }">{{ rate(top / 2) }}</span>
      <span class="ax" :style="{ top: `${(y(0) / H) * 100}%` }">0</span>
      <div class="row ends dim"><span>{{ ends[0] }}</span><span>{{ ends[1] }}</span></div>
      <div v-if="at" class="tip" :style="{ left: `${(x(hover!) / W) * 100}%` }" role="status">
        <span class="dim">{{ time(at.at) }}</span>
        <span v-for="s in series" :key="s.key" class="row" style="gap: 6px"><i :style="{ background: s.color }" /><b>{{ rate(at[s.key]) }}</b><span class="dim">{{ s.name.toLowerCase() }} a second</span></span>
      </div>
    </div>
    <div v-else style="max-height: 240px; overflow: auto">
      <table class="t">
        <thead><tr><th>Time</th><th>In a second</th><th>Out a second</th><th>Dropped</th></tr></thead>
        <tbody>
          <tr v-for="s in [...samples].reverse()" :key="s.at"><td>{{ time(s.at) }}</td><td>{{ rate(s.frames_in) }}</td><td>{{ rate(s.frames_out) }}</td><td>{{ s.dropped }}</td></tr>
        </tbody>
      </table>
    </div>
  </div>
</template>

<style scoped>
.plot { position: relative; padding-bottom: 18px; }
svg { width: 100%; height: 180px; display: block; outline-offset: 4px; touch-action: none; }
.legend { gap: 16px; font-size: 13px; }
i { display: inline-block; width: 14px; height: 2px; }
.ax { position: absolute; left: 0; transform: translateY(-50%); font-size: 11px; color: var(--dim); }
.ends { justify-content: space-between; font-size: 11px; padding-left: 52px; }
.tip {
  position: absolute; top: 4px; transform: translateX(-50%); pointer-events: none;
  background: var(--card); border: 1.5px solid var(--line); box-shadow: 3px 3px 0 var(--sh);
  padding: 6px 8px; display: flex; flex-direction: column; gap: 2px; font-size: 12px; white-space: nowrap;
}
</style>
