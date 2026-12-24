import { listOf, relayUrl } from './relayCli.js'

// Universes as a JSON list: '1,3' or '1-4' or both.
function universeList(text) {
  const all = []
  for (const part of String(text).split(/[\s,]+/).filter(Boolean)) {
    const [from, to = from] = part.split('-').map(Number)
    if (!Number.isInteger(from) || !Number.isInteger(to)) continue
    for (let u = from; u <= to && all.length < 512; u++) all.push(u)
  }
  return `[${all.join(',')}]`
}

const isLoopback = (host) => host === 'localhost' || host === '::1' || /^127\./.test(host)

// Quote a value for a POSIX shell when it needs it.
function shellQuote(value) {
  const text = String(value)
  return /^[A-Za-z0-9_./:@-]+$/.test(text) ? text : `'${text.replace(/'/g, `'\\''`)}'`
}

// The `clasp bridge` commands for a configurator state.
export function bridgeCommands(config) {
  const target = relayUrl(config)
  const cmds = []

  // clasp bridge -b PROTOCOL [-a ADDR] [--output ADDR] [-o key=value]... -r ROUTER
  const bridge = (protocol, addr, extra = []) => {
    const parts = [`clasp bridge -b ${protocol}`]
    if (addr) parts.push(`-a ${shellQuote(addr)}`)
    parts.push(...extra, `-r ${target}`)
    return parts.join(' \\\n  ')
  }

  if (config.artnetEnabled) {
    const extra = []
    if (config.artnetOutput) extra.push(`--output ${config.artnetOutput}`)
    if (String(config.artnetUniverse).trim() !== '') extra.push(`-o universe=${Number(config.artnetUniverse)}`)
    cmds.push('# Art-Net bridge (DMX over Ethernet)\n' + bridge('artnet', config.artnetBind !== '0.0.0.0:6454' && config.artnetBind, extra))
  }

  if (config.dmxEnabled) {
    const extra = [`-o interface=${config.dmxInterface}`, `-o universe=${Number(config.dmxUniverse) || 0}`]
    if (Number(config.dmxRefresh) !== 40) extra.push(`-o refresh_rate=${Number(config.dmxRefresh)}`)
    cmds.push('# DMX bridge (USB interface)\n' + bridge('dmx', config.dmxSerialPort || '/dev/ttyUSB0', extra))
  }

  if (config.sacnEnabled) {
    const extra = [`-o mode=${config.sacnMode}`, `-o 'universes=${universeList(config.sacnUniverses)}'`]
    if (config.sacnMode !== 'receiver') {
      if (Number(config.sacnPriority) !== 100) extra.push(`-o priority=${Number(config.sacnPriority)}`)
      if (config.sacnSourceName && config.sacnSourceName !== 'CLASP sACN Bridge') {
        extra.push(`-o source_name=${shellQuote(config.sacnSourceName)}`)
      }
    }
    cmds.push('# sACN bridge (E1.31 multicast)\n' + bridge('sacn', null, extra))
  }

  if (config.midiEnabled) {
    const extra = config.midiOutput ? [`--output ${shellQuote(config.midiOutput)}`] : []
    cmds.push('# MIDI bridge\n' + bridge('midi', config.midiInput, extra))
  }

  if (config.httpBridgeEnabled) {
    const extra = []
    // The bridge refuses an address other hosts can reach without a token.
    if (!isLoopback(config.httpBridgeBind)) extra.push('-o "token=$HTTP_BRIDGE_TOKEN"')
    const origins = listOf(config.httpBridgeOrigins)
    if (origins.length) extra.push(`-o ${shellQuote(`cors_origins=${JSON.stringify(origins)}`)}`)
    cmds.push('# HTTP REST bridge\n' + bridge('http', `${config.httpBridgeBind}:${config.httpBridgePort}`, extra))
  }

  if (config.wsBridgeEnabled) {
    cmds.push('# WebSocket JSON bridge\n' + bridge('websocket', `${config.wsBridgeBind}:${config.wsBridgePort}`))
  }

  if (cmds.length && config.authEnabled) {
    cmds.unshift('# The relay requires a token: export CLASP_TOKEN=... before running these')
  }
  if (!cmds.length) return '(Enable standalone bridges to generate commands)'
  return cmds.join('\n\n')
}
