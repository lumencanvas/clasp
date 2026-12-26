// Learn an address by wiggling a control, as a lighting desk learns a
// fader: open a tap on everything, note what is already moving on its own
// (sensors, clocks), then take the first other address that moves twice.

export interface Learning {
  cancel: () => void
}

const QUIET_MS = 800
const GIVE_UP_MS = 20000

interface Item { a: string; k: string; s?: string; v?: unknown }

export function learn(
  on: { listening: () => void; picked: (address: string, value: unknown) => void; failed: (why: string) => void },
): Learning {
  const scheme = location.protocol === 'https:' ? 'wss' : 'ws'
  const query = new URLSearchParams({ patterns: '/**', types: 'param,event,stream' })
  const socket = new WebSocket(`${scheme}://${location.host}/api/tap?${query}`)
  const busy = new Set<string>()
  const moved = new Map<string, number>()
  let listening = false
  let done = false
  const finish = () => {
    done = true
    window.clearTimeout(quiet)
    window.clearTimeout(giveUp)
    socket.close(1000)
  }
  const quiet = window.setTimeout(() => {
    listening = true
    on.listening()
  }, QUIET_MS)
  const giveUp = window.setTimeout(() => {
    if (done) return
    finish()
    on.failed('Nothing new moved. Move the control a few times while this is listening.')
  }, GIVE_UP_MS)
  socket.onclose = () => {
    if (done) return
    finish()
    on.failed('The tap closed. You may need the tap permission, or another tap to be closed.')
  }
  socket.onmessage = (event) => {
    if (done) return
    const batch = JSON.parse(event.data) as { items: Item[] }
    for (const item of batch.items) {
      if (!listening) {
        busy.add(item.a)
        continue
      }
      if (busy.has(item.a)) continue
      const n = (moved.get(item.a) ?? 0) + 1
      moved.set(item.a, n)
      if (n >= 2) {
        finish()
        on.picked(item.a, item.v)
        return
      }
    }
  }
  return { cancel: finish }
}
