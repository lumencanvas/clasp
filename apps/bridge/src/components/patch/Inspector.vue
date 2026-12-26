<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import type { SignalRoute } from '../../lib/types'
import { usePatch, type Device } from '../../composables/usePatch'
import { useUi } from '../../composables/useUi'
import { useConnections } from '../../composables/useConnections'
import { useRouters } from '../../composables/useRouters'
import { FEELS, curveAt, feelCurve, partOf, type Shape } from '../../lib/shape'
import { SIG_TYPES, sigColor } from '../../lib/signal-types'
import { evaluate, expressionProblem } from '../../lib/expression'
import { targetAddress } from '../../lib/route-engine'
import { endpointLabel, type Jack } from '../../lib/patch-model'
import { numeric, readout } from '../../lib/readout'
import { cableSnippet } from '../../lib/snippet'
import PIcon from './PIcon.vue'

type Cable = SignalRoute & { jacks: NonNullable<SignalRoute['jacks']>; shape: Shape }

const props = defineProps<{
  cable: Cable
  from: { device: Device; jack: Jack }
  to: { device: Device; jack: Jack }
}>()
const emit = defineEmits<{ close: [] }>()

const { reshape, setBypass, unplug, liveOf, tick, cablesInto } = usePatch()
const { mode } = useUi()
const { connections } = useConnections()
const { routers } = useRouters()

const s = computed(() => props.cable.shape)
const type = computed(() => props.from.jack.type)
const isHit = computed(() => type.value === 'hit')
const sharing = computed(() => cablesInto(props.to.device.id, props.to.jack.id).length)

function set<K extends keyof Shape>(key: K, value: Shape[K]) {
  reshape(props.cable.id, (r) => {
    r.shape = { ...(r.shape as Shape), [key]: value }
  })
}

function num(key: keyof Shape, e: Event) {
  const v = Number((e.target as HTMLInputElement).value)
  if (Number.isFinite(v)) set(key, v as any)
}

const inValue = computed(() => {
  void tick.value
  return liveOf(props.from.device.id, props.from.jack.id)?.value
})
const outValue = computed(() => {
  void tick.value
  return liveOf(props.to.device.id, props.to.jack.id)?.value
})

function fraction(v: unknown, lo: number, hi: number): number {
  const x = numeric(v)
  if (x === null || hi === lo) return 0
  return Math.min(1, Math.max(0, (x - lo) / (hi - lo)))
}

const safeEval = (text: string, v: number) => {
  try {
    return evaluate(text, v)
  } catch {
    return v
  }
}

// The transfer curve, 0 to 100 in both directions.
const curvePath = computed(() => {
  const shape = s.value
  const lo = Math.min(shape.outMin, shape.outMax)
  const hi = Math.max(shape.outMin, shape.outMax)
  const pts: string[] = []
  for (let i = 0; i <= 48; i++) {
    const t = i / 48
    const y = curveAt(shape, t, safeEval)
    const f = hi === lo ? 0 : (y - lo) / (hi - lo)
    pts.push(`${(t * 100).toFixed(1)},${(100 - Math.min(1, Math.max(0, f)) * 100).toFixed(1)}`)
  }
  return `M${pts.join(' L')}`
})

const liveDot = computed(() => {
  const x = numeric(inValue.value)
  if (x === null) return null
  const shape = s.value
  const t = partOf(shape, x)
  const lo = Math.min(shape.outMin, shape.outMax)
  const hi = Math.max(shape.outMin, shape.outMax)
  const y = curveAt(shape, t, safeEval)
  const f = hi === lo ? 0 : (y - lo) / (hi - lo)
  return { x: t * 100, y: 100 - Math.min(1, Math.max(0, f)) * 100 }
})

function feelPath(id: string) {
  const pts: string[] = []
  for (let i = 0; i <= 20; i++) {
    const t = i / 20
    pts.push(`${(t * 60).toFixed(1)},${(26 - feelCurve(id as any, t) * 22).toFixed(1)}`)
  }
  return `M${pts.join(' L')}`
}

const expression = ref(s.value.expression ?? '')
watch(() => props.cable.id, () => { expression.value = s.value.expression ?? '' })
const expressionError = computed(() => (expression.value.trim() ? expressionProblem(expression.value) : null))
function applyExpression() {
  if (expressionError.value) return
  set('expression', expression.value.trim() || undefined)
}

const hood = ref(false)
const sourceAddress = computed(() => endpointLabel(props.cable.source))
const destination = computed(() => {
  const src = props.cable.source
  const fake = { protocol: src.protocol, address: src.address ?? '/', value: 0 } as any
  const r = targetAddress(props.cable, fake, connections.value as any)
  return 'address' in r ? r.address : endpointLabel(props.cable.target)
})
const url = computed(() => {
  const r = routers.value[0]
  return r ? `ws://${r.address.replace(/^0\.0\.0\.0/, 'localhost')}` : 'ws://localhost:7330'
})
const snippet = computed(() =>
  cableSnippet({
    url: url.value,
    from: props.cable.source.address ?? sourceAddress.value,
    to: destination.value,
    type: type.value,
    shape: s.value,
  })
)
async function copySnippet() {
  await navigator.clipboard.writeText(snippet.value).catch(() => {})
}
</script>

<template>
  <aside class="inspector" aria-label="Cable">
    <header>
      <div class="ends">
        <div>
          <strong>{{ from.jack.name }}</strong>
          <span>{{ from.device.name }}</span>
        </div>
        <span class="arrow" :style="{ color: sigColor(type) }">&rarr;</span>
        <div>
          <strong>{{ to.jack.name }}</strong>
          <span>{{ to.device.name }}</span>
        </div>
      </div>
      <button class="pb-icon small" aria-label="Close" @click="emit('close')"><PIcon name="close" :size="16" /></button>
    </header>
    <p class="type">
      <span class="swatch" :style="{ background: sigColor(type) }" />
      <b>{{ SIG_TYPES[type].label }}</b> &middot; {{ SIG_TYPES[type].means }}
      <span v-if="!cable.enabled" class="pb-tag bypass">bypassed</span>
    </p>

    <div class="body">
      <section class="scope">
        <svg viewBox="-4 -4 108 108" class="curve" aria-hidden="true">
          <rect x="-4" y="-4" width="108" height="108" rx="6" class="bed" />
          <path d="M0,100 L100,0" class="diag" />
          <path :d="curvePath" class="shape" :style="{ stroke: sigColor(type) }" />
          <circle v-if="liveDot" :cx="liveDot.x" :cy="liveDot.y" r="4" class="live" />
        </svg>
        <div class="meters">
          <div class="meter">
            <div class="row"><span>Coming in</span><b>{{ readout(inValue, from.jack.unit) }}</b></div>
            <div class="bar"><i :style="{ width: fraction(inValue, s.inMin, s.inMax) * 100 + '%', background: sigColor(type) }" /></div>
          </div>
          <div class="meter">
            <div class="row"><span>Going out</span><b>{{ readout(outValue, to.jack.unit) }}</b></div>
            <div class="bar"><i :style="{ width: fraction(outValue, Math.min(s.outMin, s.outMax), Math.max(s.outMin, s.outMax)) * 100 + '%', background: sigColor(type) }" /></div>
          </div>
        </div>
      </section>

      <template v-if="isHit">
        <section>
          <h3>Hit <small>a one shot has nothing to scale</small></h3>
          <p class="note">Each hit lands as the top value. A release, such as a note off, lands as the bottom one.</p>
          <div class="pair">
            <label>On a hit <input class="pb-input" type="number" :value="s.outMax" @change="num('outMax', $event)" /></label>
            <label>On release <input class="pb-input" type="number" :value="s.outMin" @change="num('outMin', $event)" /></label>
          </div>
        </section>
      </template>
      <template v-else>
        <section>
          <h3>Range <small>map what comes in to what goes out</small></h3>
          <div class="range">
            <span>Coming in</span>
            <input class="pb-input" type="number" :value="s.inMin" aria-label="Lowest coming in" @change="num('inMin', $event)" />
            <span class="to">to</span>
            <input class="pb-input" type="number" :value="s.inMax" aria-label="Highest coming in" @change="num('inMax', $event)" />
            <span>Going out</span>
            <input class="pb-input" type="number" :value="s.outMin" aria-label="Lowest going out" @change="num('outMin', $event)" />
            <span class="to">to</span>
            <input class="pb-input" type="number" :value="s.outMax" aria-label="Highest going out" @change="num('outMax', $event)" />
          </div>
        </section>

        <section>
          <h3>Feel <small>how it responds across the sweep</small></h3>
          <div class="feels" role="radiogroup" aria-label="Feel">
            <button
              v-for="f in FEELS"
              :key="f.id"
              role="radio"
              :aria-checked="s.feel === f.id"
              :class="{ on: s.feel === f.id }"
              @click="set('feel', f.id)"
            >
              <svg viewBox="-2 0 64 30" aria-hidden="true"><path :d="feelPath(f.id)" /></svg>
              {{ f.label }}
            </button>
          </div>
        </section>

        <section>
          <h3>Smooth <small>soften sudden jumps</small></h3>
          <div class="slider">
            <input class="pb-range" type="range" min="0" max="0.95" step="0.05" :value="s.smooth" aria-label="Smooth" @input="num('smooth', $event)" />
            <b>{{ Math.round(s.smooth * 100) }}%</b>
          </div>
        </section>

        <section class="toggle">
          <div><h3>Flip</h3><small>turn it upside down</small></div>
          <button class="pb-switch" role="switch" :aria-checked="s.flip" aria-label="Flip" @click="set('flip', !s.flip)" />
        </section>

        <section class="toggle">
          <div><h3>Make it a switch</h3><small>on or off when it crosses a point</small></div>
          <button class="pb-switch" role="switch" :aria-checked="s.asSwitch" aria-label="Make it a switch" @click="set('asSwitch', !s.asSwitch)" />
        </section>
        <div v-if="s.asSwitch" class="slider sub">
          <span>Flips at</span>
          <input class="pb-range" type="range" min="0.01" max="0.99" step="0.01" :value="s.threshold" aria-label="Switch point" @input="num('threshold', $event)" />
          <b>{{ Math.round(s.threshold * 100) }}%</b>
        </div>
      </template>

      <section class="toggle">
        <div><h3>Limit</h3><small>keep the output between a floor and a ceiling</small></div>
        <button class="pb-switch" role="switch" :aria-checked="s.limit" aria-label="Limit" @click="set('limit', !s.limit)" />
      </section>
      <div v-if="s.limit" class="pair sub">
        <label>Floor <input class="pb-input" type="number" :value="s.floor" @change="num('floor', $event)" /></label>
        <label>Ceiling <input class="pb-input" type="number" :value="s.ceiling" @change="num('ceiling', $event)" /></label>
      </div>

      <section v-if="sharing > 1" class="sharing">
        <h3>Sharing {{ to.jack.name }} <small>{{ sharing }} cables land here</small></h3>
        <p class="note">The latest value wins. Bypass the others while this one should lead.</p>
      </section>

      <template v-if="mode === 'pro'">
        <section>
          <h3>Rate cap <small>stop a fast source flooding a slow target</small></h3>
          <div class="slider">
            <input class="pb-range" type="range" min="0" max="120" step="5" :value="s.maxRate ?? 0" aria-label="Rate cap" @input="num('maxRate', $event)" />
            <b>{{ s.maxRate ? `${s.maxRate} a second` : 'none' }}</b>
          </div>
        </section>
        <section>
          <h3>Expression <small>runs on the value going out, as <code>value</code></small></h3>
          <input
            v-model="expression"
            class="pb-input"
            placeholder="value * 2"
            spellcheck="false"
            aria-label="Expression"
            @change="applyExpression"
            @keydown.enter="applyExpression"
          />
          <p v-if="expressionError" class="err">{{ expressionError }}</p>
          <p v-else class="note">sin, cos, abs, min, max, pow, sqrt, floor, ceil, round, clamp, lerp, step; ^ for powers; a ? b : c.</p>
        </section>
        <section class="hood">
          <button class="hood-btn" :aria-expanded="hood" @click="hood = !hood">
            <PIcon name="code" :size="16" /> Under the hood <PIcon name="chevron" :size="14" :class="{ open: hood }" />
          </button>
          <div v-if="hood" class="code">
            <dl>
              <dt>Type</dt><dd>{{ SIG_TYPES[type].clasp }}, {{ SIG_TYPES[type].qos }}</dd>
              <dt>From</dt><dd>{{ sourceAddress }}</dd>
              <dt>To</dt><dd>{{ destination }}</dd>
              <dt>Path</dt><dd>{{ from.device.protocol }} &rarr; Studio &rarr; {{ to.device.protocol }}</dd>
            </dl>
            <pre>{{ snippet }}</pre>
            <button class="pb-btn small" @click="copySnippet"><PIcon name="copy" :size="14" /> Copy the code</button>
          </div>
        </section>
      </template>
    </div>

    <footer>
      <button class="pb-btn" @click="setBypass(cable.id, cable.enabled)">{{ cable.enabled ? 'Bypass' : 'Turn back on' }}</button>
      <button class="pb-btn danger" @click="unplug(cable.id); emit('close')">Unplug cable</button>
    </footer>
  </aside>
</template>

<style scoped>
.inspector {
  position: absolute;
  top: 0;
  right: 0;
  bottom: 0;
  width: 404px;
  z-index: 20;
  display: flex;
  flex-direction: column;
  background: var(--paper);
  border-left: 1.5px solid var(--rule);
  box-shadow: -4px 0 0 var(--cast-lo);
  animation: slide .16s ease-out;
}
@keyframes slide { from { transform: translateX(24px); opacity: 0; } }
header { display: flex; justify-content: space-between; gap: var(--sp3); padding: var(--sp4) var(--sp4) var(--sp2); }
.ends { display: flex; align-items: flex-start; gap: var(--sp3); min-width: 0; }
.ends > div { display: flex; flex-direction: column; min-width: 0; }
.ends strong { font: 600 17px/1.2 var(--font-display); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.ends span { color: var(--pencil); font: 600 12px/1.3 var(--font-body); }
.arrow { font: 700 20px/1 var(--font-body); margin-top: 1px; }
.type { display: flex; align-items: center; gap: 6px; padding: 0 var(--sp4) var(--sp3); color: var(--graphite); font: 500 13px/1.3 var(--font-body); border-bottom: 1.5px solid var(--rule); }
.type b { color: var(--ink); }
.swatch { width: 10px; height: 10px; border-radius: 3px; }
.bypass { background: var(--amber-wash); color: var(--amber); margin-left: auto; }

.body { flex: 1; overflow: auto; padding: 0 var(--sp4); }
section { padding: var(--sp4) 0; border-bottom: 1.5px solid var(--seam); }
h3 { font: 600 15px/1.2 var(--font-display); margin-bottom: var(--sp2); }
h3 small, .toggle small { font: 500 12px/1.3 var(--font-body); color: var(--pencil); margin-left: 6px; }
.toggle small { margin-left: 0; display: block; }
.toggle { display: flex; align-items: center; justify-content: space-between; gap: var(--sp3); }
.toggle h3 { margin: 0; }
.note { color: var(--graphite); font: 500 13px/1.45 var(--font-body); margin-bottom: var(--sp2); }
.err { color: var(--ember); font: 600 12px/1.4 var(--font-body); margin-top: 6px; }

.scope { display: flex; gap: var(--sp4); align-items: center; }
.curve { width: 112px; height: 112px; flex: none; }
.bed { fill: var(--leaf); stroke: var(--rule); stroke-width: 1.5; }
.diag { stroke: var(--rule); stroke-dasharray: 3 3; fill: none; }
.shape { fill: none; stroke-width: 3; stroke-linecap: round; }
.live { fill: var(--ink); stroke: var(--leaf); stroke-width: 2; }
.meters { flex: 1; display: flex; flex-direction: column; gap: var(--sp4); }
.meter .row { display: flex; justify-content: space-between; font: 700 13px/1 var(--font-body); margin-bottom: 6px; }
.meter .row b { font: 600 14px/1 var(--font-code); }
.bar { height: 10px; border-radius: 5px; background: var(--well); overflow: hidden; }
.bar i { display: block; height: 100%; border-radius: 5px; transition: width .08s linear; }

.range { display: grid; grid-template-columns: 78px 1fr 20px 1fr; align-items: center; gap: var(--sp2); font: 700 13px/1 var(--font-body); }
.range .to { color: var(--pencil); text-align: center; font-weight: 500; }
.pair { display: grid; grid-template-columns: 1fr 1fr; gap: var(--sp3); }
.pair label { display: flex; flex-direction: column; gap: 4px; font: 700 13px/1 var(--font-body); }
.sub { padding: 0 0 var(--sp4); border-bottom: 1.5px solid var(--seam); }

.feels { display: grid; grid-template-columns: repeat(3, 1fr); gap: var(--sp2); }
.feels button {
  display: flex; flex-direction: column; align-items: center; gap: 4px;
  padding: var(--sp2) 4px;
  border: 1.5px solid var(--rule); border-radius: var(--r-ctl);
  background: var(--leaf); color: var(--ink);
  font: 700 12px/1 var(--font-body); cursor: pointer;
  box-shadow: var(--block-lo);
}
.feels button svg { width: 60px; height: 28px; }
.feels path { fill: none; stroke: var(--graphite); stroke-width: 2; stroke-linecap: round; }
.feels button.on { background: var(--verdigris-wash); border-color: var(--verdigris); }
.feels button.on path { stroke: var(--verdigris); }

.slider { display: flex; align-items: center; gap: var(--sp3); }
.slider b { min-width: 86px; text-align: right; font: 600 13px/1 var(--font-code); color: var(--graphite); }
.slider span { font: 700 13px/1 var(--font-body); white-space: nowrap; }

.sharing { background: var(--amber-wash); margin: var(--sp3) calc(-1 * var(--sp4)) 0; padding: var(--sp3) var(--sp4); border: 0; }

.hood { border-bottom: 0; }
.hood-btn {
  width: 100%; display: flex; align-items: center; gap: var(--sp2);
  padding: var(--sp3); border: 1.5px solid var(--rule); border-radius: var(--r-ctl);
  background: var(--leaf); color: var(--ink); font: 700 14px/1 var(--font-body); cursor: pointer;
}
.hood-btn svg:last-child { margin-left: auto; transition: transform .15s; }
.hood-btn svg.open { transform: rotate(90deg); }
.code { margin-top: var(--sp3); padding: var(--sp3); border-radius: var(--r-ctl); background: var(--code-bed); color: var(--code-ink); }
.code dl { display: grid; grid-template-columns: 52px 1fr; gap: 4px var(--sp2); font: 500 12px/1.4 var(--font-code); margin-bottom: var(--sp3); }
.code dt { opacity: .6; }
.code dd { word-break: break-all; }
.code pre { font: 500 11.5px/1.5 var(--font-code); white-space: pre-wrap; word-break: break-word; margin-bottom: var(--sp3); }
code { font-family: var(--font-code); }

footer { display: grid; grid-template-columns: 1fr 1fr; gap: var(--sp2); padding: var(--sp3) var(--sp4); border-top: 1.5px solid var(--rule); background: var(--paper-worn); }
</style>
