<script setup lang="ts">
import { computed } from 'vue'
import type { Device } from '../../composables/usePatch'
import { usePatch } from '../../composables/usePatch'
import { useUi } from '../../composables/useUi'
import { categoryOf } from '../../lib/catalog'
import { KIND_NAMES, endpointLabel, isIndustrial, jackKey, type Jack, type Side } from '../../lib/patch-model'
import { gatewaySays, pointPath } from '../../lib/industrial'
import { namespaceOf } from '../../lib/signal-address'
import { useGateways } from '../../composables/useGateways'
import { readout } from '../../lib/readout'
import { problemOf } from '../../lib/device-help'
import { sigColor } from '../../lib/signal-types'
import PIcon from './PIcon.vue'

const props = defineProps<{
  device: Device
  side: Side
  /** Jack keys with a cable. */
  wired: Set<string>
  /** The port a cable is being pulled from. */
  pending: { side: Side; key: string } | null
  /** Jack keys of the selected cable. */
  lit: Set<string>
}>()

const emit = defineEmits<{
  port: [device: string, jack: string, phase: 'down' | 'up']
  learn: [device: string]
  addTarget: [device: string]
  edit: [device: Device]
  editJack: [device: Device, jack: Jack]
}>()

const { liveOf, tick, learning, outputs, inputs } = usePatch()
const { mode } = useUi()
const { statusOf, qualityOf } = useGateways()

// What an industrial device's gateway says, while it runs.
const gateway = computed(() => {
  const c = props.device.connection
  if (!c || !isIndustrial(props.device.protocol) || !(c.status === 'connected' || c.status === 'running')) return null
  return gatewaySays(statusOf(c.id), props.device.protocol)
})

/**
 * What a point's gateway says of it: why it is not read, or why its value
 * (shown) is in doubt. Null when it is good.
 */
function pointQuality(jack: Jack): { why: string; doubt: boolean } | null {
  const c = props.device.connection
  if (!gateway.value || !c?.points) return null
  const ns = namespaceOf(props.device.protocol as any, c.namespace)
  const p = c.points.find((x) => `${ns}${pointPath(x)}` === jack.endpoint.address)
  const why = p ? qualityOf(c.id, p.name) : undefined
  if (!p || !why) return null
  return { why, doubt: statusOf(c.id)?.doubtful?.includes(p.name) ?? false }
}

const icon = computed(() => {
  if (props.device.protocol === 'test') return 'wave'
  if (props.device.protocol === 'clasp') return 'studio'
  return props.device.connection ? categoryOf(props.device.connection, props.side)?.icon ?? 'plug' : 'plug'
})

const kind = computed(() => {
  const d = props.device
  if (d.protocol === 'test') return 'built in'
  if (d.protocol === 'clasp') return 'anything on the Studio'
  const name = KIND_NAMES[d.protocol] ?? d.protocol
  // A device on both rails shows twice: say so, so it is not taken for a copy.
  const other = props.side === 'in' ? outputs.value : inputs.value
  if (d.connection && other.some((o) => o.id === d.id)) {
    return `${name}, also ${props.side === 'in' ? 'an output' : 'an input'}`
  }
  return name
})

const status = computed(() => {
  const c = props.device.connection
  if (!c) return { cls: 'live', text: 'Ready' }
  if (c.status === 'error') return { cls: 'bad', text: c.error || 'Not working' }
  if (c.routerConnected === false && c.routerError) return { cls: 'bad', text: `No Studio: ${c.routerError}` }
  if (c.status === 'reconnecting') return { cls: 'busy', text: c.error ? `Reconnecting: ${c.error}` : 'Reconnecting' }
  if (c.status === 'starting') return { cls: 'busy', text: 'Starting' }
  if (gateway.value) return gateway.value
  if (c.status === 'connected' || c.status === 'running') return { cls: 'live', text: 'Working' }
  return { cls: '', text: 'Stopped' }
})

// A device that is not working says why on its face, not in a tooltip.
const problem = computed(() => {
  const c = props.device.connection
  if (!c) return null
  if (c.status === 'error') return problemOf(props.device.protocol, c.error || '')
  if (c.routerConnected === false && c.routerError) {
    return { title: 'Not on the Studio', hint: `It cannot reach the Studio: ${c.routerError}` }
  }
  return gateway.value?.problem ?? null
})

const isLearning = computed(() => learning.value?.device === props.device.id)

function value(jack: Jack) {
  void tick.value
  return liveOf(props.device.id, jack.id)
}

function fresh(jack: Jack): boolean {
  void tick.value
  const v = liveOf(props.device.id, jack.id)
  return !!v && Date.now() - v.at < 400
}

function key(jack: Jack) {
  return jackKey(props.device.id, jack.id)
}

function portState(jack: Jack) {
  const k = key(jack)
  return {
    wired: props.wired.has(k),
    pending: props.pending?.key === k && props.pending.side === props.side,
    lit: props.lit.has(k),
    target: !!props.pending && props.pending.side !== props.side,
  }
}
</script>

<template>
  <article class="device pb-card" :class="[side, { learning: isLearning }]">
    <header>
      <span class="ico"><PIcon :name="icon" :size="18" /></span>
      <div class="who">
        <button class="name" :title="'Edit ' + device.name" @click="emit('edit', device)">{{ device.name }}</button>
        <span class="kind">{{ kind }}</span>
      </div>
      <span class="pb-dot" :class="status.cls" :title="status.text" role="img" :aria-label="status.text" />
    </header>

    <div v-if="problem" class="problem" role="alert">
      <b>{{ problem.title }}</b>
      <span>{{ problem.hint }}</span>
      <button class="pb-btn small" @click="emit('edit', device)">Settings</button>
    </div>
    <p v-else-if="gateway?.note" class="note">{{ gateway.note }}</p>

    <ul class="jacks">
      <li
        v-for="jack in device.jacks"
        :key="jack.id"
        class="jack"
        :class="{ fresh: fresh(jack), lit: portState(jack).lit }"
      >
        <span class="type" :style="{ background: sigColor(jack.type) }" :title="jack.type" />
        <button class="label" :title="'Edit ' + jack.name" @click="emit('editJack', device, jack)">
          <span class="jname">{{ jack.name }}</span>
          <span v-if="mode === 'pro'" class="addr">{{ endpointLabel(jack.endpoint) }}</span>
        </button>
        <span v-if="pointQuality(jack) && !pointQuality(jack)!.doubt" class="pb-readout bad" :title="pointQuality(jack)!.why">not read</span>
        <span v-else class="pb-readout" :class="{ doubt: pointQuality(jack) }" :title="pointQuality(jack)?.why">{{ readout(value(jack)?.value, jack.unit) }}</span>
        <button
          class="port"
          :data-port="`${side}:${key(jack)}`"
          :class="portState(jack)"
          :style="{ '--sig': sigColor(jack.type) }"
          :aria-label="(side === 'in' ? 'Cable from ' : 'Cable to ') + jack.name"
          @pointerdown.stop.prevent="emit('port', device.id, jack.id, 'down')"
          @pointerup.stop="emit('port', device.id, jack.id, 'up')"
          @click="$event.detail === 0 && (emit('port', device.id, jack.id, 'down'), emit('port', device.id, jack.id, 'up'))"
        />
      </li>
    </ul>

    <div v-if="side === 'in' && device.protocol !== 'test'" class="more">
      <button class="pb-btn small quiet" :class="{ on: isLearning }" @click="emit('learn', device.id)">
        <PIcon name="ear" :size="15" />
        {{ isLearning ? 'Listening' : device.jacks.length ? 'Listen for more' : 'Listen for controls' }}
      </button>
    </div>
    <div v-else-if="side === 'out'" class="more">
      <button class="pb-btn small quiet" @click="emit('addTarget', device.id)">
        <PIcon name="plus" :size="15" />
        {{ device.jacks.length ? 'Add a target' : 'Add what it should control' }}
      </button>
    </div>
  </article>
</template>

<style scoped>
.device { overflow: visible; }
.device.learning { border-color: var(--verdigris); box-shadow: 0 0 0 3px var(--verdigris-wash), var(--block); }
header {
  display: flex;
  align-items: center;
  gap: var(--sp3);
  padding: var(--sp3) var(--sp3) var(--sp2);
}
.ico {
  display: grid;
  place-items: center;
  width: 34px;
  height: 34px;
  flex: none;
  border: 1.5px solid var(--rule);
  border-radius: var(--r-ctl);
  background: var(--paper-worn);
  color: var(--graphite);
}
.who { flex: 1; min-width: 0; display: flex; flex-direction: column; }
.name {
  border: 0;
  background: none;
  padding: 0;
  text-align: left;
  color: var(--ink);
  font: 600 15px/1.2 var(--font-display);
  cursor: pointer;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.name:hover { color: var(--verdigris); }
.kind { color: var(--pencil); font: 600 12px/1.3 var(--font-body); }

.jacks { list-style: none; border-top: 1.5px solid var(--seam); }
.jack {
  position: relative;
  display: flex;
  align-items: center;
  gap: var(--sp2);
  min-height: 38px;
  padding: 4px var(--sp3);
  border-bottom: 1.5px solid var(--seam);
}
.jack:last-child { border-bottom: 0; }
.jack.lit { background: var(--verdigris-wash); }
.type { width: 8px; height: 8px; border-radius: 2px; flex: none; }
.label {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  border: 0;
  padding: 0;
  background: none;
  text-align: left;
  color: var(--ink);
  cursor: pointer;
}
.jname { font: 700 13px/1.25 var(--font-body); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.addr { font: 500 11px/1.3 var(--font-code); color: var(--pencil); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.jack.fresh .pb-readout { background: var(--verdigris-wash); color: var(--verdigris-deep); }

.port {
  position: absolute;
  top: 50%;
  width: 20px;
  height: 20px;
  margin-top: -10px;
  border: 2.5px solid var(--dust);
  border-radius: 50%;
  background: var(--leaf);
  cursor: crosshair;
  z-index: 3;
  transition: transform .1s;
  touch-action: none;
}
.in .port { right: -11px; }
.out .port { left: -11px; }
.port::after {
  content: '';
  position: absolute;
  inset: 3px;
  border-radius: 50%;
  background: transparent;
}
.port.wired { border-color: var(--sig); }
.port.wired::after { background: var(--sig); opacity: .35; }
.port:hover, .port.pending, .port:focus-visible { transform: scale(1.25); border-color: var(--sig); outline: none; }
.port.pending::after { background: var(--sig); opacity: 1; }
.port.target { animation: pb-ready 1s infinite; }
.port.lit { border-color: var(--sig); box-shadow: 0 0 0 4px color-mix(in srgb, var(--sig) 25%, transparent); }
@keyframes pb-ready { 50% { box-shadow: 0 0 0 5px var(--verdigris-wash); } }

.more { padding: 4px var(--sp2) var(--sp2); border-top: 1.5px solid var(--seam); }
.more .pb-btn { width: 100%; justify-content: flex-start; color: var(--graphite); }
.more .pb-btn.on { color: var(--verdigris); }
.problem { display: flex; flex-direction: column; align-items: flex-start; gap: 4px; margin: 0 var(--sp3) var(--sp3); padding: var(--sp2) var(--sp3); border-radius: var(--r-ctl); background: var(--ember-wash); border: 1.5px solid var(--ember-rule); color: var(--ink); font: 500 13px/1.4 var(--font-body); }
.problem b { color: var(--ember); font-weight: 800; }
.problem .pb-btn { margin-top: 4px; }
.note { margin: 0 var(--sp3) var(--sp3); padding: var(--sp2) var(--sp3); border-radius: var(--r-ctl); background: var(--amber-wash); color: var(--ink); font: 500 12px/1.4 var(--font-body); }
.pb-dot.warn { background: var(--amber); }
.pb-readout.bad { color: var(--ember); cursor: help; }
.pb-readout.doubt { text-decoration: underline dotted var(--amber); text-underline-offset: 3px; cursor: help; }
</style>
