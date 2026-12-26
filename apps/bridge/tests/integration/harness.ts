/**
 * The app without its window: the real electron/ipc modules with `electron`
 * stubbed, a real clasp-service and clasp-router, and the real renderer
 * composables running the signal routes. Loopback only.
 */
import { createRequire } from 'node:module'
import { spawn } from 'node:child_process'
import { once } from 'node:events'
import dgram from 'node:dgram'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'

const require = createRequire(import.meta.url)
const root = path.resolve(__dirname, '../../../..')

/** A folder with the binaries, or null when they are not built. */
function binaryDir(): string | null {
  const dirs = [process.env.CLASP_BIN_DIR, 'target/debug', 'target/release']
    .filter((d): d is string => Boolean(d))
    .map((d) => path.resolve(root, d))
  return dirs.find((d) => ['clasp-service', 'clasp-router', 'clasp'].every((b) => fs.existsSync(path.join(d, b)))) ?? null
}

export const binaries = binaryDir()

export async function until(check: () => unknown, what: string, ms = 5000) {
  const end = Date.now() + ms
  while (!check()) {
    if (Date.now() > end) throw new Error(`Timed out waiting for ${what}`)
    await new Promise((r) => setTimeout(r, 10))
  }
}

export const settle = (ms = 300) => new Promise((r) => setTimeout(r, ms))

/** A UDP socket on loopback that keeps what it receives. */
export async function udp(port = 0) {
  const socket = dgram.createSocket('udp4')
  const packets: Buffer[] = []
  socket.on('message', (m) => packets.push(m))
  socket.bind(port, '127.0.0.1')
  await once(socket, 'listening')
  return {
    packets,
    send: (data: Buffer, to: number) => socket.send(data, to, '127.0.0.1'),
    close: () => socket.close(),
  }
}

const pad = (s: string) => Buffer.from(s.padEnd((Math.floor(s.length / 4) + 1) * 4, '\0'))

/** An OSC message with one float32. */
export function oscFloat(address: string, value: number): Buffer {
  const arg = Buffer.alloc(4)
  arg.writeFloatBE(value)
  return Buffer.concat([pad(address), pad(',f'), arg])
}

export function oscBundle(...messages: Buffer[]): Buffer {
  const parts = [pad('#bundle'), Buffer.from([0, 0, 0, 0, 0, 0, 0, 1])]
  for (const m of messages) {
    const size = Buffer.alloc(4)
    size.writeUInt32BE(m.length)
    parts.push(size, m)
  }
  return Buffer.concat(parts)
}

export const oscAddress = (packet: Buffer) => packet.subarray(0, packet.indexOf(0)).toString()

/** Universe and levels of an ArtDmx packet. */
export function artDmx(packet: Buffer) {
  if (packet.subarray(0, 8).toString() !== 'Art-Net\0' || packet.readUInt16LE(8) !== 0x5000) return null
  return { universe: packet.readUInt16LE(14), levels: packet.subarray(18) }
}

/** A router the app does not run, as on another machine. */
export async function startRouter(port: number, token?: string) {
  const auth = token ? ['--auth-mode', 'authenticated', '--token', token] : []
  const proc = spawn(path.join(binaries!, 'clasp-router'), ['--listen', `127.0.0.1:${port}`, ...auth], { stdio: 'ignore' })
  const { waitForPort } = require('../../electron/ipc/wait-for-port.js')
  if (!(await waitForPort('127.0.0.1', port))) throw new Error(`No router on ${port}`)
  return async () => {
    proc.kill()
    if (proc.exitCode === null && proc.signalCode === null) await once(proc, 'exit')
  }
}

export async function startApp() {
  const userData = fs.mkdtempSync(path.join(os.tmpdir(), 'clasp-bridge-test-'))
  fs.symlinkSync(binaries!, path.join(userData, 'bin'))
  const handlers = new Map<string, (event: null, arg?: any) => any>()
  const sent: { channel: string; data: any }[] = []

  const id = require.resolve('electron')
  require.cache[id] = {
    id, filename: id, loaded: true, children: [], paths: [],
    exports: {
      app: { isPackaged: true, getPath: () => userData, getVersion: () => 'test' },
      ipcMain: { handle: (name: string, fn: any) => handlers.set(name, fn) },
      dialog: {},
    },
  } as any
  ;(process as any).resourcesPath = userData

  const ipc = '../../electron/ipc'
  const state = require(`${ipc}/state.js`)
  const service = require(`${ipc}/bridge-service.js`)
  const { stopAllServers } = require(`${ipc}/server-manager.js`)
  require(`${ipc}/files.js`).registerFileHandlers()
  require(`${ipc}/diagnostics.js`).registerDiagnosticsHandlers()

  const call = (name: string, arg?: any) => Promise.resolve(handlers.get(name)!(null, arg))
  // The renderer: what preload.js exposes, and localStorage.
  const stored = new Map<string, string>()
  ;(globalThis as any).localStorage = {
    getItem: (k: string) => stored.get(k) ?? null,
    setItem: (k: string, v: string) => void stored.set(k, v),
  }
  ;(globalThis as any).window = {
    clasp: {
      exportCommands: (s: any) => call('export-commands', structuredClone(s)),
      healthCheck: (i: string) => call('health-check', i),
      routeSignal: (s: any) => call('route-signal', structuredClone(s)),
      startServer: (c: any) => call('start-server', structuredClone(c)),
      stopServer: (i: string) => call('stop-server', i),
      sendTestSignal: (s: any) => call('send-test-signal', structuredClone(s)),
    },
  }
  const { useRoutes } = await import('../../src/composables/useRoutes')
  const { useRouters } = await import('../../src/composables/useRouters')
  const { useConnections } = await import('../../src/composables/useConnections')
  const routes = useRoutes()
  const routers = useRouters()
  const connections = useConnections()
  state.setMainWindow({
    webContents: {
      send(channel: string, data: any) {
        sent.push({ channel, data })
        // As App.vue does.
        // Signals reach the window in batches (electron/ipc/signal-batch.js).
        if (channel === 'signals') for (const signal of data.signals) void routes.processSignal(signal)
        if (channel === 'server-status') routers.handleStatusUpdate(data)
        if (channel === 'bridge-router-status') connections.handleRouterStatus(data)
      },
    },
  })

  service.startBridgeService()
  await until(() => state.isBridgeReady(), 'the bridge service')

  return {
    sent,
    call,
    state,
    routes,
    routers,
    connections,
    /** Add a connection as the form does; wait until its router has it. */
    async connect(config: any) {
      await connections.add(config)
      await until(() => state.bridgeRouterConnections.get(config.id)?.welcomed, `${config.id} on the router`)
    },
    async stop() {
      await stopAllServers()
      service.stopBridgeService()
      await until(() => state.getBridgeService() === null, 'the service to stop')
      fs.rmSync(userData, { recursive: true, force: true })
    },
  }
}
