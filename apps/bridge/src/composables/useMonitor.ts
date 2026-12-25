import { ref, readonly, computed } from 'vue'
import type { AnyProtocol, Signal } from '../lib/types'

const signals = ref<Signal[]>([])
const paused = ref(false)
const maxSignals = ref(200)
const monitorFilter = ref('')
const protocolFilter = ref('all')
const signalRate = ref(0)

let signalCount = 0
// New signals wait here, newest last, and join the list a few times a
// second: thousands a second, each put on a reactive list, froze the window.
let fresh: Signal[] = []
let freshTimer: ReturnType<typeof setTimeout> | null = null
const SHOW_EVERY_MS = 100
let rateInterval: ReturnType<typeof setInterval> | null = null

function startRateCounter() {
  if (rateInterval) clearInterval(rateInterval)
  rateInterval = setInterval(() => {
    signalRate.value = signalCount
    signalCount = 0
  }, 1000)
}

function stopRateCounter() {
  if (rateInterval) {
    clearInterval(rateInterval)
    rateInterval = null
  }
}

function addSignal(signal: Signal) {
  if (paused.value) return

  signalCount++
  fresh.push({
    ...signal,
    timestamp: Date.now(),
    protocol: signal.protocol || detectProtocol(signal),
  })
  if (fresh.length >= maxSignals.value * 2) fresh = fresh.slice(-maxSignals.value)
  if (!freshTimer) freshTimer = setTimeout(showFresh, SHOW_EVERY_MS)
}

/** Signals that came but were not shown one by one (see signal-batch.js). */
function countSignals(n: number) {
  if (n > 0 && !paused.value) signalCount += n
}

function showFresh() {
  freshTimer = null
  if (!fresh.length) return
  const newest = fresh.reverse()
  fresh = []
  signals.value = newest.concat(signals.value).slice(0, maxSignals.value)
}

function detectProtocol(signal: Signal): AnyProtocol {
  if (signal.address?.startsWith('/mqtt/')) return 'mqtt'
  if (signal.address?.startsWith('/osc/')) return 'osc'
  if (signal.address?.startsWith('/')) return 'clasp'
  if (signal.topic !== undefined) return 'mqtt'
  if (signal.channel !== undefined && (signal.note !== undefined || signal.cc !== undefined)) return 'midi'
  if (signal.universe !== undefined) return 'artnet'
  return 'clasp'
}

function togglePause() {
  paused.value = !paused.value
}

function clear() {
  fresh = []
  signals.value = []
}

function setMaxSignals(max: number) {
  maxSignals.value = max
  if (signals.value.length > max) signals.value = signals.value.slice(0, max)
}

function setFilter(filter: string) {
  monitorFilter.value = filter.toLowerCase()
}

function setProtocolFilter(filter: string) {
  protocolFilter.value = filter
}

const filteredSignals = computed(() => {
  let result = signals.value
  if (protocolFilter.value && protocolFilter.value !== 'all') {
    result = result.filter(s => s.protocol === protocolFilter.value)
  }
  if (monitorFilter.value) {
    result = result.filter(s =>
      (s.address && s.address.toLowerCase().includes(monitorFilter.value)) ||
      (s.bridgeId && s.bridgeId.toLowerCase().includes(monitorFilter.value)) ||
      (s.serverName && s.serverName.toLowerCase().includes(monitorFilter.value))
    )
  }
  return result.slice(0, 100)
})

export function useMonitor() {
  return {
    signals: readonly(signals),
    filteredSignals,
    paused: readonly(paused),
    maxSignals: readonly(maxSignals),
    monitorFilter: readonly(monitorFilter),
    protocolFilter: readonly(protocolFilter),
    signalRate: readonly(signalRate),
    startRateCounter,
    stopRateCounter,
    addSignal,
    countSignals,
    togglePause,
    clear,
    setMaxSignals,
    setFilter,
    setProtocolFilter,
  }
}
