// The patchbay's state: jacks per device, live readouts, learning, cables
// (signal routes with a shape), the test signal generator, undo and redo.

import { computed, ref, shallowRef, triggerRef } from 'vue'
import type { Connection, Signal, SignalRoute } from '../lib/types'
import {
  STUDIO, isCable, jackKey, makeCable, newId, receives, sends,
  type DeviceJacks, type Jack, type Side,
} from '../lib/patch-model'
import { matchesSource } from '../lib/route-engine'
import { readJacks } from '../lib/patch-check'
import { guessType, nativeRange } from '../lib/signal-types'
import { forgetSmoothing } from '../lib/shape'
import { STARTER_OUT } from '../lib/recipes'
import { loadFromStorage, saveToStorage } from './useStorage'
import { useConnections } from './useConnections'
import { useRoutes } from './useRoutes'
import { useNotifications } from './useNotifications'

/** The test signal device. */
export const TEST = 'test'

interface Stored {
  jacks: Record<string, DeviceJacks>
  /** Devices that are not connections, and the sides they show on. */
  extras: { id: string; side: Side }[]
  /** Names the user gave the extras. */
  names: Record<string, string>
  /**
   * The rails a connection was put on. A device that both sends and
   * receives shows only where it was added, until it is put on the other
   * side too. Connections with no entry (older boards) show everywhere
   * they can.
   */
  sides?: Record<string, Side[]>
}

const state = ref<Stored>({ jacks: {}, extras: [], names: {}, sides: {} })

function save() {
  saveToStorage('patch', state.value)
}

function load() {
  const saved = loadFromStorage<Partial<Stored>>('patch', {})
  // Read like a file: one bad jack must not stop routing at every launch.
  state.value = { jacks: readJacks(saved.jacks), extras: saved.extras ?? [], names: saved.names ?? {}, sides: saved.sides ?? {} }
}

// ---------- devices ----------

export interface Device {
  id: string
  name: string
  protocol: string
  connection?: Connection
  jacks: Jack[]
}

function jacksOf(id: string): DeviceJacks {
  return state.value.jacks[id] ?? { inputs: [], outputs: [] }
}

function extraName(id: string, side: Side): string {
  if (state.value.names[id]) return state.value.names[id]
  if (id === TEST) return 'Test signals'
  return side === 'in' ? 'From the Studio' : 'To the Studio'
}

function devicesOn(side: Side): Device[] {
  const { connections } = useConnections()
  const list: Device[] = []
  for (const c of connections.value as Connection[]) {
    if (side === 'in' ? !sends(c) : !receives(c)) continue
    const j = jacksOf(c.id)
    if (!shownOn(c.id, side, j)) continue
    list.push({
      id: c.id,
      name: c.name,
      protocol: c.protocol || c.type,
      connection: c,
      jacks: side === 'in' ? j.inputs : j.outputs,
    })
  }
  for (const e of state.value.extras.filter((x) => x.side === side)) {
    const j = jacksOf(e.id)
    list.push({
      id: e.id,
      name: extraName(e.id, side),
      protocol: e.id === TEST ? 'test' : 'clasp',
      jacks: side === 'in' ? j.inputs : j.outputs,
    })
  }
  return list
}

function shownOn(id: string, side: Side, j: DeviceJacks): boolean {
  const placed = state.value.sides?.[id]
  if (!placed || placed.includes(side)) return true
  // Jacks already on this side keep it there.
  return (side === 'in' ? j.inputs : j.outputs).length > 0
}

/** A new connection shows only on the rail it was added to. */
function placeNew(id: string, side: Side) {
  state.value.sides = { ...(state.value.sides ?? {}), [id]: [side] }
  save()
}

/** Put a connection on a rail too, or take it off one. */
function placeOn(id: string, side: Side, on: boolean) {
  const sides = { ...(state.value.sides ?? {}) }
  const now = new Set<Side>(sides[id] ?? ['in', 'out'])
  if (on) now.add(side)
  else now.delete(side)
  sides[id] = [...now]
  state.value.sides = sides
  save()
}

/** Whether a connection shows on a rail. */
function isOn(id: string, side: Side): boolean {
  return shownOn(id, side, jacksOf(id))
}

const inputs = computed(() => devicesOn('in'))
const outputs = computed(() => devicesOn('out'))

function addExtra(id: string, side: Side) {
  if (state.value.extras.some((e) => e.id === id && e.side === side)) return
  record()
  state.value.extras.push({ id, side })
  if (id === TEST) addTestJacks()
  save()
}

function renameExtra(id: string, name: string) {
  state.value.names[id] = name
  save()
}

// ---------- jacks ----------

function findJack(device: string, side: Side, id: string): Jack | undefined {
  const j = jacksOf(device)
  return (side === 'in' ? j.inputs : j.outputs).find((x) => x.id === id)
}

function addJack(device: string, side: Side, jack: Omit<Jack, 'id'> & { id?: string }): Jack {
  record()
  const j = state.value.jacks[device] ?? (state.value.jacks[device] = { inputs: [], outputs: [] })
  const full: Jack = { ...jack, id: jack.id ?? newId('j') }
  ;(side === 'in' ? j.inputs : j.outputs).push(full)
  save()
  return full
}

function updateJack(device: string, side: Side, id: string, change: Partial<Omit<Jack, 'id'>>) {
  const jack = findJack(device, side, id)
  if (!jack) return
  record()
  Object.assign(jack, change)
  // A cable keeps a copy of its jacks' endpoints for the route engine.
  const { routes, replaceAll } = useRoutes()
  if (change.endpoint) {
    replaceAll((routes.value as SignalRoute[]).map((r) => {
      if (!isCable(r)) return r
      const [d, jid] = side === 'in' ? r.jacks.in : r.jacks.out
      if (d !== device || jid !== id) return r
      return side === 'in' ? { ...r, source: { ...jack.endpoint } } : { ...r, target: { ...jack.endpoint } }
    }))
  }
  save()
}

function removeJack(device: string, side: Side, id: string) {
  record()
  const j = state.value.jacks[device]
  if (!j) return
  if (side === 'in') j.inputs = j.inputs.filter((x) => x.id !== id)
  else j.outputs = j.outputs.filter((x) => x.id !== id)
  dropCables((r) => {
    const [d, jid] = side === 'in' ? r.jacks.in : r.jacks.out
    return d === device && jid === id
  })
  save()
}

/** Forget a device's jacks and cables: it was removed. */
function forgetDevice(device: string) {
  record()
  delete state.value.jacks[device]
  if (state.value.sides) delete state.value.sides[device]
  state.value.extras = state.value.extras.filter((e) => e.id !== device)
  dropCables((r) => r.jacks.in[0] === device || r.jacks.out[0] === device)
  save()
}

function removeExtra(device: string, side: Side) {
  record()
  state.value.extras = state.value.extras.filter((e) => !(e.id === device && e.side === side))
  const j = state.value.jacks[device]
  if (j) {
    if (side === 'in') j.inputs = []
    else j.outputs = []
  }
  dropCables((r) => (side === 'in' ? r.jacks.in[0] : r.jacks.out[0]) === device)
  save()
}

// ---------- cables ----------

const cables = computed(() => {
  const { routes } = useRoutes()
  return (routes.value as SignalRoute[]).filter(isCable)
})

function dropCables(which: (r: SignalRoute & { jacks: NonNullable<SignalRoute['jacks']> }) => boolean) {
  const { routes, replaceAll } = useRoutes()
  const all = routes.value as SignalRoute[]
  const keep = all.filter((r) => !isCable(r) || !which(r))
  if (keep.length !== all.length) replaceAll(keep)
}

/** Cables already landing on an output jack. */
function cablesInto(device: string, jack: string) {
  return cables.value.filter((c) => c.jacks.out[0] === device && c.jacks.out[1] === jack)
}

function connect(from: [string, string], to: [string, string], quiet = false): SignalRoute | null {
  const { notify } = useNotifications()
  const a = findJack(from[0], 'in', from[1])
  const b = findJack(to[0], 'out', to[1])
  if (!a || !b) return null
  if (cables.value.some((c) => c.jacks.in.join() === from.join() && c.jacks.out.join() === to.join())) {
    if (!quiet) notify(`${a.name} already runs to ${b.name}`, 'info')
    return null
  }
  const sharing = cablesInto(to[0], to[1]).length
  record()
  const cable = makeCable({ device: from[0], jack: a }, { device: to[0], jack: b })
  const { add } = useRoutes()
  add(cable)
  if (!quiet) notify(
    sharing
      ? `Cabled ${a.name} to ${b.name}. ${sharing + 1} cables land there now; the latest value wins.`
      : `Cabled ${a.name} to ${b.name}`,
    'success'
  )
  return cable
}

function unplug(id: string) {
  record()
  const { remove } = useRoutes()
  forgetSmoothing(id)
  remove(id)
}

function setBypass(id: string, bypass: boolean) {
  record()
  const { update } = useRoutes()
  update(id, (r) => { r.enabled = !bypass })
}

/** Shape edits come in bursts from sliders: one undo step per burst. */
let shapingId: string | null = null
let shapingTimer: ReturnType<typeof setTimeout> | null = null
function reshape(id: string, change: (route: SignalRoute) => void) {
  if (shapingId !== id || !shapingTimer) record()
  shapingId = id
  if (shapingTimer) clearTimeout(shapingTimer)
  shapingTimer = setTimeout(() => { shapingTimer = null }, 600)
  const { update } = useRoutes()
  update(id, change)
}

// ---------- live values ----------

/** Last value per jack key; `tick` changes at most every 50 ms. */
const live = new Map<string, { value: any; at: number }>()
const fired = new Map<string, number>()
const tick = shallowRef(0)
let tickQueued = false

function touched() {
  if (tickQueued) return
  tickQueued = true
  setTimeout(() => {
    tickQueued = false
    tick.value++
    triggerRef(tick)
  }, 50)
}

function liveOf(device: string, jack: string) {
  return live.get(jackKey(device, jack))
}

function firedAt(cable: string): number {
  return fired.get(cable) ?? 0
}

/** Every signal the app sees: readouts, learning, the input meter. */
function onSignal(signal: Signal) {
  if (!signal.address) return
  const { connections } = useConnections()
  const conns = connections.value as Connection[]
  const now = Date.now()
  let hit = false
  for (const [device, j] of Object.entries(state.value.jacks)) {
    if (!j.inputs.length) continue
    const conn = conns.find((c) => c.id === device)
    // A connection's own signals carry its id; the Studio's are `clasp`.
    if (conn ? signal.bridgeId !== device : signal.protocol !== 'clasp') continue
    for (const jack of j.inputs) {
      if (matchesSource(signal, jack.endpoint, conns as any)) {
        live.set(jackKey(device, jack.id), { value: signal.value, at: now })
        hit = true
      }
    }
  }
  if (learning.value) capture(signal, conns)
  if (hit) touched()
}

function onOutputs(outputs: { route: SignalRoute; value: any }[]) {
  const now = Date.now()
  for (const { route, value } of outputs) {
    fired.set(route.id, now)
    if (route.jacks) live.set(jackKey(route.jacks.out[0], route.jacks.out[1]), { value, at: now })
  }
  touched()
}

// ---------- learning ----------

export interface Heard {
  address: string
  protocol: string
  value: any
  count: number
  at: number
  note?: number
}

const learning = ref<{ device: string } | null>(null)
const heard = shallowRef<Heard[]>([])

function startLearning(device: string) {
  learning.value = { device }
  heard.value = []
}

function stopLearning() {
  learning.value = null
  heard.value = []
}

function capture(signal: Signal, conns: Connection[]) {
  const device = learning.value!.device
  const conn = conns.find((c) => c.id === device)
  if (conn ? signal.bridgeId !== device : signal.protocol !== 'clasp' || signal.forwarded) return
  const note = signal.protocol === 'midi' && typeof signal.value?.note === 'number' ? signal.value.note : undefined
  const key = note === undefined ? signal.address! : `${signal.address}#${note}`
  const list = heard.value.slice()
  const found = list.find((h) => (h.note === undefined ? h.address : `${h.address}#${h.note}`) === key)
  if (found) {
    found.value = signal.value
    found.count++
    found.at = Date.now()
  } else {
    if (list.length >= 64) return
    list.push({
      address: signal.address!,
      protocol: signal.protocol || 'clasp',
      value: signal.value,
      count: 1,
      at: Date.now(),
      note,
    })
  }
  heard.value = list
}

/** Turn something heard into an input jack. */
function keepHeard(device: string, h: Heard, name: string): Jack {
  const range = nativeRange(h.protocol, h.address)
  const endpoint = h.note === undefined
    ? { protocol: h.protocol as any, address: h.address }
    : { protocol: h.protocol as any, address: h.address, midiNumber: h.note }
  return addJack(device, 'in', {
    name,
    endpoint,
    type: guessType(h.protocol, h.address, h.value),
    min: range.min,
    max: range.max,
    unit: range.unit,
  })
}

// ---------- test signals ----------

const TEST_JACKS: Omit<Jack, 'id'>[] = [
  { name: 'Slow wave', endpoint: { protocol: 'clasp', address: '/bridge/test/slow' }, type: 'value', min: 0, max: 1, unit: '' },
  { name: 'Fast wave', endpoint: { protocol: 'clasp', address: '/bridge/test/fast' }, type: 'flow', min: 0, max: 1, unit: '' },
  { name: 'Beat', endpoint: { protocol: 'clasp', address: '/bridge/test/beat' }, type: 'hit', min: 0, max: 1, unit: '' },
]

function addTestJacks() {
  const j = state.value.jacks[TEST] ?? (state.value.jacks[TEST] = { inputs: [], outputs: [] })
  if (!j.inputs.length) j.inputs = TEST_JACKS.map((t, i) => ({ ...t, endpoint: { ...t.endpoint }, id: `t${i}` }))
}

let generator: ReturnType<typeof setInterval> | null = null

/**
 * Run the test signals while the device is on the board. They go straight
 * into the route engine as Studio signals, so a patch works with no gear
 * and no router traffic for the source.
 */
function runGenerator(handle: (signal: Signal) => void) {
  if (generator) return
  let beat = 0
  generator = setInterval(() => {
    if (!state.value.extras.some((e) => e.id === TEST)) return
    const t = Date.now() / 1000
    handle({ protocol: 'clasp', bridgeId: TEST, address: '/bridge/test/slow', value: 0.5 + 0.5 * Math.sin(t * 2 * Math.PI * 0.1) })
    handle({ protocol: 'clasp', bridgeId: TEST, address: '/bridge/test/fast', value: 0.5 + 0.5 * Math.sin(t * 2 * Math.PI * 1.5) })
    const b = Math.floor(t * 2)
    if (b !== beat) {
      beat = b
      handle({ protocol: 'clasp', bridgeId: TEST, address: '/bridge/test/beat', value: 1 })
    }
  }, 40)
}

// ---------- undo and redo ----------

interface Snapshot { state: string; routes: string }
const past: Snapshot[] = []
const future: Snapshot[] = []
const history = ref(0)

function snapshot(): Snapshot {
  const { routes } = useRoutes()
  return { state: JSON.stringify(state.value), routes: JSON.stringify(routes.value) }
}

/** Remember the board as it is, before a change. */
// Inside together(), the steps are one undo step: the snapshot is taken
// once, before the first of them.
let grouped = 0

function record() {
  if (grouped) return
  past.push(snapshot())
  if (past.length > 100) past.shift()
  future.length = 0
  history.value++
}

function restore(s: Snapshot) {
  const { replaceAll } = useRoutes()
  state.value = JSON.parse(s.state)
  replaceAll(JSON.parse(s.routes))
  save()
  history.value++
}

/** Run `steps` as one undo step: a recipe, the starter board. */
function together<T>(steps: () => T): T {
  record()
  grouped++
  try {
    return steps()
  } finally {
    grouped--
  }
}

function undo() {
  const s = past.pop()
  if (!s) return
  future.push(snapshot())
  restore(s)
  history.value++
}

function redo() {
  const s = future.pop()
  if (!s) return
  past.push(snapshot())
  restore(s)
  history.value++
}

const canUndo = computed(() => history.value >= 0 && past.length > 0)
const canRedo = computed(() => history.value >= 0 && future.length > 0)

/** Replace the whole board: opening a patch file. */
function replaceBoard(next: Stored, routes: SignalRoute[]) {
  record()
  state.value = next
  const { replaceAll } = useRoutes()
  replaceAll(routes)
  save()
}

/**
 * The starter board: test signals into the Studio, two cables already
 * moving, so a first look shows what a patch does.
 */
function makeStarter() {
  together(() => starterBoard())
  const { notify } = useNotifications()
  notify('Test signals are running into the Studio. Click a cable to shape it.', 'success')
}

function starterBoard() {
  addExtra(TEST, 'in')
  addExtra(STUDIO, 'out')
  const outs = STARTER_OUT.map((t) => addJack(STUDIO, 'out', { ...t, endpoint: { ...t.endpoint, protocol: 'clasp' } }))
  const level = connect([TEST, 't0'], [STUDIO, outs[0].id], true)
  if (level?.shape) reshape(level.id, (r) => { r.shape = { ...r.shape!, feel: 'easeout' } })
  connect([TEST, 't2'], [STUDIO, outs[1].id], true)
}

export function usePatch() {
  return {
    state,
    placeNew,
    placeOn,
    isOn,
    load,
    inputs,
    outputs,
    cables,
    addExtra,
    removeExtra,
    renameExtra,
    findJack,
    addJack,
    updateJack,
    removeJack,
    forgetDevice,
    cablesInto,
    connect,
    unplug,
    setBypass,
    reshape,
    tick,
    liveOf,
    firedAt,
    onSignal,
    onOutputs,
    learning,
    heard,
    startLearning,
    stopLearning,
    keepHeard,
    runGenerator,
    undo,
    redo,
    canUndo,
    canRedo,
    record,
    together,
    replaceBoard,
    makeStarter,
    STUDIO,
  }
}
