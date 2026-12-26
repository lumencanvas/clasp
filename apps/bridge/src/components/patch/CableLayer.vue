<script setup lang="ts">
// Cables between jack ports. Ports live in the device cards; each frame
// this measures where they are and redraws the paths directly, so cables
// follow scrolling and resizing without Vue re-rendering per frame.
import { onBeforeUnmount, onMounted, ref } from 'vue'
import type { SignalRoute } from '../../lib/types'
import type { SigType } from '../../lib/signal-types'
import { jackKey, type Side } from '../../lib/patch-model'
import { usePatch } from '../../composables/usePatch'

type Cable = SignalRoute & { jacks: NonNullable<SignalRoute['jacks']> }

const props = defineProps<{
  cables: Cable[]
  typeOf: (cable: Cable) => SigType
  selected: string | null
  pending: { side: Side; key: string; type: SigType } | null
}>()
const emit = defineEmits<{ select: [id: string] }>()

const { firedAt } = usePatch()

const svg = ref<SVGSVGElement | null>(null)
const parts = new Map<string, { line: SVGPathElement; hit: SVGPathElement; dot: SVGCircleElement }>()
const pendingPath = ref<SVGPathElement | null>(null)
let pointer: { x: number; y: number } | null = null
let frame = 0

function partRef(id: string, which: 'line' | 'hit' | 'dot') {
  return (el: any) => {
    const p = parts.get(id) ?? ({} as any)
    if (el) {
      p[which] = el
      parts.set(id, p)
    } else if (parts.has(id)) {
      delete p[which]
      if (!p.line && !p.hit && !p.dot) parts.delete(id)
    }
  }
}

/** Where a port is, relative to the layer; clamped into its rail's view. */
function portAt(side: Side, key: string, box: DOMRect): { x: number; y: number; hidden: boolean } | null {
  const root = svg.value?.parentElement
  const el = root?.querySelector<HTMLElement>(`[data-port="${side}:${CSS.escape(key)}"]`)
  if (!el) return null
  const r = el.getBoundingClientRect()
  let y = r.top + r.height / 2
  let hidden = false
  const rail = el.closest<HTMLElement>('.rail-scroll')
  if (rail) {
    const v = rail.getBoundingClientRect()
    if (y < v.top + 4) { y = v.top + 4; hidden = true }
    if (y > v.bottom - 4) { y = v.bottom - 4; hidden = true }
  }
  return { x: r.left + r.width / 2 - box.left, y: y - box.top, hidden }
}

/**
 * A cable's curve. One whose end is scrolled out of view does not sag: it
 * would hang past the rail's edge, over the Add buttons and the footer.
 */
function pathBetween(a: { x: number; y: number }, b: { x: number; y: number }, hang = true): string {
  const dx = Math.max(40, Math.abs(b.x - a.x) * 0.45)
  const dist = Math.hypot(b.x - a.x, b.y - a.y)
  const sag = hang ? Math.min(70, dist * 0.12) : 0
  return `M${a.x.toFixed(1)},${a.y.toFixed(1)} C${(a.x + dx).toFixed(1)},${(a.y + sag).toFixed(1)} ${(b.x - dx).toFixed(1)},${(b.y + sag).toFixed(1)} ${b.x.toFixed(1)},${b.y.toFixed(1)}`
}

function draw() {
  frame = requestAnimationFrame(draw)
  const el = svg.value
  if (!el) return
  const box = el.getBoundingClientRect()
  const now = Date.now()
  for (const cable of props.cables) {
    const p = parts.get(cable.id)
    if (!p?.line) continue
    const a = portAt('in', jackKey(...cable.jacks.in), box)
    const b = portAt('out', jackKey(...cable.jacks.out), box)
    if (!a || !b) {
      p.line.style.display = 'none'
      if (p.hit) p.hit.style.display = 'none'
      if (p.dot) p.dot.style.display = 'none'
      continue
    }
    const d = pathBetween(a, b, !a.hidden && !b.hidden)
    p.line.style.display = ''
    p.line.setAttribute('d', d)
    p.line.classList.toggle('far', a.hidden || b.hidden)
    if (p.hit) {
      p.hit.style.display = ''
      p.hit.setAttribute('d', d)
    }
    const since = now - firedAt(cable.id)
    const type = props.typeOf(cable)
    p.line.classList.toggle('flash', type === 'hit' && since < 160)
    if (p.dot) {
      const moving = cable.enabled && since < 500 && type !== 'hit'
      p.dot.style.display = moving ? '' : 'none'
      if (moving) {
        const len = p.line.getTotalLength()
        const t = ((now / 1400) + (cable.id.charCodeAt(cable.id.length - 1) % 10) / 10) % 1
        const pt = p.line.getPointAtLength(len * t)
        p.dot.setAttribute('cx', pt.x.toFixed(1))
        p.dot.setAttribute('cy', pt.y.toFixed(1))
      }
    }
  }
  const pp = pendingPath.value
  if (pp) {
    const start = props.pending ? portAt(props.pending.side, props.pending.key, box) : null
    if (start && pointer) {
      const end = { x: pointer.x - box.left, y: pointer.y - box.top }
      pp.style.display = 'inline'
      pp.setAttribute('d', props.pending!.side === 'in' ? pathBetween(start, end) : pathBetween(end, start))
    } else {
      pp.style.display = 'none'
    }
  }
}

function move(e: PointerEvent) {
  pointer = { x: e.clientX, y: e.clientY }
}

onMounted(() => {
  window.addEventListener('pointermove', move)
  frame = requestAnimationFrame(draw)
})
onBeforeUnmount(() => {
  window.removeEventListener('pointermove', move)
  cancelAnimationFrame(frame)
})
</script>

<template>
  <svg ref="svg" class="cables" :class="{ focus: !!selected }">
    <g
      v-for="cable in cables"
      :key="cable.id"
      class="cable"
      :class="{ off: !cable.enabled, chosen: cable.id === selected }"
      :style="{ '--sig': `var(--sig-${typeOf(cable)})` }"
    >
      <path :ref="partRef(cable.id, 'line')" class="line" />
      <circle :ref="partRef(cable.id, 'dot')" class="dot" r="4" style="display: none" />
      <path
        :ref="partRef(cable.id, 'hit')"
        class="hit"
        pathLength="100"
        @click.stop="emit('select', cable.id)"
      />
    </g>
    <path
      ref="pendingPath"
      class="pending"
      :style="{ '--sig': pending ? `var(--sig-${pending.type})` : 'var(--verdigris)' }"
    />
  </svg>
</template>

<style scoped>
.cables {
  position: absolute;
  inset: 0;
  width: 100%;
  height: 100%;
  overflow: visible;
  pointer-events: none;
  z-index: 2;
}
.line {
  fill: none;
  stroke: var(--sig);
  stroke-width: 3;
  stroke-linecap: round;
  transition: opacity .15s, stroke-width .1s;
  filter: drop-shadow(0 2px 0 var(--cast-lo));
}
.line.far { opacity: .35; }
.line.flash { stroke-width: 6; }
.off .line { stroke-dasharray: 2 7; opacity: .55; }
.focus .cable:not(.chosen) .line { opacity: .18; }
.chosen .line { stroke-width: 5; }
.dot { fill: var(--leaf); stroke: var(--sig); stroke-width: 2.5; }
.hit {
  fill: none;
  stroke: transparent;
  stroke-width: 16;
  /* Leave the ends to the ports under them. */
  stroke-dasharray: 0 6 88 6;
  pointer-events: stroke;
  cursor: pointer;
}
.cable:hover .line { stroke-width: 4.5; }
.pending {
  fill: none;
  stroke: var(--sig);
  stroke-width: 3;
  stroke-dasharray: 6 6;
  stroke-linecap: round;
  display: none;
}
</style>
