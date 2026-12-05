import type { BridgeProtocol, BridgeOptions } from './types'

/** Default ports for bridge protocols (0: none to publish). */
const DEFAULT_PORTS: Record<BridgeProtocol, number> = {
  osc: 9000,
  midi: 0, // MIDI port, not a network port
  mqtt: 0, // connects out to a broker
  artnet: 6454,
  sacn: 5568,
  dmx: 0, // serial port
  websocket: 8080,
  http: 3000,
  socketio: 0, // connects out to a server
}

/** Protocols whose port is UDP. */
const UDP = new Set<BridgeProtocol>(['osc', 'artnet', 'sacn'])

/** Quote a value for a POSIX shell when it needs it. */
function shellQuote(value: string): string {
  return /^[A-Za-z0-9_./:@=-]+$/.test(value) ? value : `'${value.replace(/'/g, `'\\''`)}'`
}

/**
 * Bridge command generator for `clasp bridge`. Does not spawn processes:
 * gives the CLI command, the environment variables the CLI reads, and a
 * Docker Compose service.
 */
export class BridgeCommand {
  readonly protocol: BridgeProtocol
  readonly routerUrl: string
  readonly options: BridgeOptions

  constructor(protocol: BridgeProtocol, routerUrl: string, options: BridgeOptions = {}) {
    this.protocol = protocol
    this.routerUrl = routerUrl
    this.options = options
  }

  /** The protocol side's address (`--addr`), or undefined for the CLI default. */
  get addr(): string | undefined {
    const o = this.options
    if (o.addr) return o.addr
    if (this.protocol === 'mqtt' && o.broker) return o.broker.replace(/^mqtts?:\/\//, '')
    if (this.protocol === 'dmx' && o.serial) return o.serial
    if (o.port !== undefined && DEFAULT_PORTS[this.protocol] > 0 && this.protocol !== 'sacn') {
      return `0.0.0.0:${o.port}`
    }
    return undefined
  }

  /** Protocol options (`-o key=value`, or `CLASP_BRIDGE_OPTIONS`). */
  get bridgeOptions(): Record<string, unknown> {
    const o = this.options
    const out: Record<string, unknown> = {}
    if (this.protocol === 'mqtt' && o.topics?.length) out.topics = o.topics
    if (o.universe !== undefined) {
      if (this.protocol === 'sacn') out.universes = [o.universe]
      else if (this.protocol === 'artnet' || this.protocol === 'dmx') out.universe = o.universe
    }
    return { ...out, ...(o.extra ?? {}) }
  }

  /** The CLI command to run this bridge. The token is left to `CLASP_TOKEN`. */
  get command(): string {
    const parts = ['clasp', 'bridge', '-b', this.protocol]
    const addr = this.addr
    if (addr) parts.push('-a', shellQuote(addr))
    if (this.options.output) parts.push('--output', shellQuote(this.options.output))
    for (const [key, value] of Object.entries(this.bridgeOptions)) {
      const text = typeof value === 'string' ? value : JSON.stringify(value)
      parts.push('-o', shellQuote(`${key}=${text}`))
    }
    parts.push('-r', shellQuote(this.routerUrl))
    return parts.join(' ')
  }

  /** The environment variables `clasp bridge` reads, as name to value. */
  get env(): Record<string, string> {
    const env: Record<string, string> = {
      CLASP_BRIDGE_PROTOCOL: this.protocol,
      CLASP_ROUTER: this.routerUrl,
    }
    const addr = this.addr
    if (addr) env.CLASP_BRIDGE_ADDR = addr
    if (this.options.output) env.CLASP_BRIDGE_OUTPUT = this.options.output
    const options = this.bridgeOptions
    if (Object.keys(options).length) env.CLASP_BRIDGE_OPTIONS = JSON.stringify(options)
    if (this.options.token) env.CLASP_TOKEN = this.options.token
    return env
  }

  /**
   * A Docker Compose service entry. The image must contain the `clasp` CLI
   * (`cargo install clasp-cli`); set it with `options.image`.
   */
  toDockerCompose(): string {
    const port = this.options.port ?? DEFAULT_PORTS[this.protocol]
    const lines = [
      `  bridge-${this.protocol}:`,
      `    image: ${this.options.image ?? 'clasp-cli'}`,
      `    command: ["clasp", "bridge"]`,
    ]
    if (port > 0) {
      lines.push(`    ports:`)
      lines.push(`      - "${port}:${port}/${UDP.has(this.protocol) ? 'udp' : 'tcp'}"`)
    }
    lines.push(`    environment:`)
    for (const [name, value] of Object.entries(this.env)) {
      lines.push(`      ${name}: ${JSON.stringify(value)}`)
    }
    return lines.join('\n')
  }

  /** The environment variables in `.env` format. */
  toEnv(): string {
    return Object.entries(this.env)
      .map(([name, value]) => `${name}=${shellQuote(value)}`)
      .join('\n')
  }
}
