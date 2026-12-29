<script setup lang="ts">
import { onMounted, onUnmounted } from 'vue'
import ToastContainer from './components/shared/ToastContainer.vue'
import { useElectron } from './composables/useElectron'
import { useRouters } from './composables/useRouters'
import { useConnections } from './composables/useConnections'
import { convertSavedLinks } from './composables/useDirectLinks'
import { useRoutes } from './composables/useRoutes'
import { useMonitor } from './composables/useMonitor'
import { useDevices } from './composables/useDevices'
import { useTokens } from './composables/useTokens'
import { useLogs } from './composables/useLogs'
import { useDiagnostics } from './composables/useDiagnostics'
import { useLearnMode } from './composables/useLearnMode'
import { usePatch } from './composables/usePatch'
import { useGateways } from './composables/useGateways'
import { useStudio } from './composables/useStudio'
import { useNotifications } from './composables/useNotifications'

const { on } = useElectron()
const { restore: restoreRouters, handleStatusUpdate: handleRouterStatus } = useRouters()
const { restore: restoreConnections, handleStatusUpdate: handleConnStatus, handleRouterStatus: handleBridgeRouterStatus, handleBridgeEvent } = useConnections()
const { load: loadRoutes, processSignal, onOutputs } = useRoutes()
const { addSignal, countSignals, startRateCounter, stopRateCounter } = useMonitor()
const { load: loadDevices, upsert: upsertDevice } = useDevices()
const { load: loadTokens } = useTokens()
const { addServerLog } = useLogs()
const { checkBridgeStatus, updateStats, setBridgeReady, setBridgeProtocols } = useDiagnostics()
const { handleSignal: handleLearnSignal } = useLearnMode()
const patch = usePatch()
const gateways = useGateways()
const { ensureStudio } = useStudio()
const { notify } = useNotifications()

const cleanups: Array<() => void> = []

onMounted(async () => {
  // Load persisted data
  loadRoutes()
  patch.load()
  loadTokens()

  // Set up IPC event listeners
  cleanups.push(on('deviceFound', (device) => {
    upsertDevice(device)
  }))
  const handle = (signal: any) => {
    addSignal(signal)
    patch.onSignal(signal)
    gateways.onSignal(signal)
    processSignal(signal)
  }
  cleanups.push(on('signals', (batch: { signals: any[]; count: number }) => {
    // Values replaced within the batch still count toward the rate.
    countSignals(batch.count - batch.signals.length)
    for (const signal of batch.signals) {
      if (handleLearnSignal(signal)) continue
      handle(signal)
    }
  }))
  cleanups.push(onOutputs((outputs) => patch.onOutputs(outputs)))
  patch.runGenerator(handle)
  cleanups.push(on('serverStatus', (status) => {
    if (!handleRouterStatus(status)) {
      handleConnStatus(status)
    }
  }))
  cleanups.push(on('serverLog', (data) => {
    addServerLog(data.serverId, data.log)
  }))
  cleanups.push(on('serverStatsUpdate', (stats) => {
    updateStats(stats)
  }))
  cleanups.push(on('bridgeReady', (ready) => {
    setBridgeReady(ready)
    notify(ready ? 'Bridge service connected' : 'Bridge service disconnected', ready ? 'success' : 'error')
  }))
  cleanups.push(on('bridgeProtocols', (protocols) => {
    setBridgeProtocols(protocols)
  }))
  cleanups.push(on('bridgeEvent', handleBridgeEvent))
  cleanups.push(on('bridgeRouterStatus', (status) => {
    handleBridgeRouterStatus(status)
  }))

  // Wait for bridge service, then restore state. The listeners above are on
  // already: what is restored reports through them
  await checkBridgeStatus()
  await restoreRouters()
  await ensureStudio()
  await restoreConnections()
  await convertSavedLinks()
  await loadDevices()

  // Start signal rate counter
  startRateCounter()
})

onUnmounted(() => {
  stopRateCounter()
  cleanups.forEach(fn => fn())
})
</script>

<template>
  <router-view />
  <ToastContainer />
</template>
