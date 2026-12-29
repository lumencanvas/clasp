// Numbers, times and values as people read them.

export function count(n: number): string {
  return n.toLocaleString('en-US')
}

export function duration(seconds: number): string {
  if (seconds < 60) return `${seconds} s`
  const minutes = Math.floor(seconds / 60)
  if (minutes < 60) return `${minutes} min`
  const hours = Math.floor(minutes / 60)
  if (hours < 48) return `${hours} h ${minutes % 60} min`
  return `${Math.floor(hours / 24)} d ${hours % 24} h`
}

export function ago(epochMs: number): string {
  const seconds = Math.max(0, Math.round((Date.now() - epochMs) / 1000))
  return seconds < 2 ? 'just now' : `${duration(seconds)} ago`
}

export function clock(epochMs: number): string {
  const d = new Date(epochMs)
  const pad = (n: number, w = 2) => String(n).padStart(w, '0')
  return `${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}.${pad(d.getMilliseconds(), 3)}`
}

export function date(epochSeconds: number): string {
  return new Date(epochSeconds * 1000).toLocaleString('en-US', {
    month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit',
  })
}

export function value(v: unknown, max = 80): string {
  let text: string
  if (typeof v === 'string') text = JSON.stringify(v)
  else if (typeof v === 'number') text = Number.isInteger(v) ? String(v) : v.toFixed(4).replace(/0+$/, '').replace(/\.$/, '')
  else text = JSON.stringify(v)
  return text.length > max ? `${text.slice(0, max - 1)}...` : text
}

/** What a transport label means to a person. */
export function speaks(transport: string | null): string {
  switch (transport) {
    case 'websocket': return 'WebSocket'
    case 'quic': return 'QUIC'
    case 'tcp': return 'TCP'
    case 'mqtt': return 'MQTT'
    case 'osc': return 'OSC'
    case 'internal': return 'Built in'
    default: return transport ?? 'Unknown'
  }
}

/** A rate a second: whole numbers from 10 up, one decimal below. */
export function rate(n: number): string {
  if (n >= 1000) return `${(n / 1000).toFixed(n >= 10000 ? 0 : 1)}k`
  return n >= 10 || n === 0 ? Math.round(n).toLocaleString('en-US') : n.toFixed(1)
}

export function bytes(n: number): string {
  if (n < 1024) return `${n} B`
  const units = ['KB', 'MB', 'GB', 'TB']
  let v = n / 1024
  let i = 0
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024
    i++
  }
  return `${v.toFixed(v >= 100 ? 0 : 1)} ${units[i]}`
}
