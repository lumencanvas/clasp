// The `clasp-relay` command for a configurator state. Every flag here is
// one the relay has (docs/reference/relay-cli.md); a flag is only written
// when its value differs from the relay's default.

// Defaults of the settings added for 5.0 (production and cluster).
export const PRODUCTION_DEFAULTS = {
  wsTls: false,
  maxQueuedBytes: 1048576,
  maxQueuedMessages: 256,
  maxSubscriptions: 1000,
  rateLimit: 1000,
  rateBurst: 0,
  adminPort: 0,
  trustedProxies: '',
  tokenSigningKey: '',
  clusterEnabled: false,
  natsUrl: 'nats://nats:4222',
  podId: '',
  stateBackend: 'memory',
  kvReplicas: 1,
  strictParams: '',
  replayPatterns: '',
  welcomeSnapshot: '',
  redisUrl: '',
}

// Comma or newline separated values, trimmed, empty ones left out.
export function listOf(text) {
  return String(text || '')
    .split(/[\n,]/)
    .map((s) => s.trim())
    .filter(Boolean)
}

export function relayCli(config) {
  const lines = ['clasp-relay']
  const f = (flag, val, def) => {
    if (val !== def && val !== '' && val !== false && val !== undefined) lines.push(`  ${flag} ${val}`)
  }
  const b = (flag, val) => {
    if (val) lines.push(`  ${flag}`)
  }

  f('--ws-port', config.wsPort, 7330)
  f('--host', config.host, '0.0.0.0')
  f('--name', `"${config.name}"`, `"CLASP Relay"`)
  b('--no-websocket', config.noWebsocket)
  f('--max-sessions', config.maxSessions, 1000)
  f('--session-timeout', config.sessionTimeout, 300)
  f('--max-subscriptions', config.maxSubscriptions, 1000)
  f('--max-queued-bytes', config.maxQueuedBytes, 1048576)
  f('--max-queued-messages', config.maxQueuedMessages, 256)
  f('--rate-limit', config.rateLimit, 1000)
  f('--rate-burst', config.rateBurst, 0)

  // A listener is turned on by giving its port; there are no on/off flags.
  if (config.authEnabled) {
    lines.push(`  --auth-port ${config.authPort}`)
    f('--auth-db', config.authDb, 'relay-auth.db')
    if (config.adminTokenPath) f('--admin-token', config.adminTokenPath, '')
    f('--token-ttl', config.tokenTtl, 86400)
    if (config.corsOrigin) f('--cors-origin', config.corsOrigin, '')
    if (config.adminPort) lines.push(`  --admin-port ${config.adminPort}`)
    for (const proxy of listOf(config.trustedProxies)) lines.push(`  --trusted-proxy ${proxy}`)
    if (config.tokenSigningKey) f('--token-signing-key', config.tokenSigningKey, '')
  }

  const tlsFiles = Boolean(config.certPath && config.keyPath)
  const needsCert = config.quicEnabled || config.wsTls
  if (config.wsTls && !config.noWebsocket) lines.push('  --ws-tls')
  if (config.quicEnabled) lines.push(`  --quic-port ${config.quicPort}`)
  if (needsCert) {
    if (config.certPath) f('--cert', config.certPath, '')
    if (config.keyPath) f('--key', config.keyPath, '')
  }

  if (config.mqttEnabled) {
    lines.push(`  --mqtt-port ${config.mqttPort}`)
    f('--mqtt-namespace', config.mqttNamespace, '/mqtt')
    // With certificate files MQTT is served over TLS. Without them an
    // authenticated relay warns unless plaintext tokens are accepted.
    if (needsCert && tlsFiles) lines.push('  --mqtt-tls')
    else if (config.authEnabled) lines.push('  --allow-plaintext-mqtt')
  }

  if (config.oscEnabled) {
    lines.push(`  --osc-port ${config.oscPort}`)
    f('--osc-namespace', config.oscNamespace, '/osc')
    // OSC has no authentication; an authenticated relay warns unless told
    // to accept that.
    if (config.authEnabled) lines.push('  --allow-unauthenticated-osc')
  }

  f('--param-ttl', config.paramTtl, 3600)
  f('--signal-ttl', config.signalTtl, 3600)
  b('--no-ttl', config.noTtl)

  if (config.persistEnabled) {
    f('--persist', config.persistPath || 'relay-state.json', '')
    f('--persist-interval', config.persistInterval, 30)
  }

  if (config.journalEnabled) {
    if (config.journalMemory) lines.push('  --journal-memory')
    else f('--journal', config.journalPath || 'relay-journal.db', '')
  }

  if (config.appConfigEnabled) {
    lines.push('  --app-config app-config.json')
  } else if (config.authEnabled) {
    // Guest and register need app config scope templates
    lines.push('  --no-guest')
    lines.push('  --no-register')
  }

  if (config.rulesEnabled) f('--rules', config.rulesPath, '')

  if (config.federationEnabled) {
    if (config.federationHub) f('--federation-hub', config.federationHub, '')
    if (config.federationId) f('--federation-id', config.federationId, '')
    for (const ns of Array.isArray(config.federationNamespaces) ? config.federationNamespaces : []) {
      if (ns) f('--federation-namespace', ns, '')
    }
    if (config.federationToken) f('--federation-token', config.federationToken, '')
  }

  if (config.clusterEnabled) {
    f('--nats-url', config.natsUrl, '')
    if (config.podId) f('--pod-id', config.podId, '')
    f('--state-backend', config.stateBackend, 'memory')
    if (config.stateBackend === 'kv') {
      f('--kv-replicas', config.kvReplicas, 1)
      for (const pattern of listOf(config.strictParams)) lines.push(`  --strict-params '${pattern}'`)
    }
    for (const pattern of listOf(config.replayPatterns)) lines.push(`  --replay-pattern '${pattern}'`)
    if (config.welcomeSnapshot) f('--welcome-snapshot', config.welcomeSnapshot, '')
    if (config.redisUrl) f('--redis-url', config.redisUrl, '')
  }

  if (config.healthEnabled) {
    lines.push(`  --health-port ${config.healthPort}`)
    f('--health-host', config.healthHost, '127.0.0.1')
  }

  if (config.metricsEnabled) {
    lines.push(`  --metrics-port ${config.metricsPort}`)
    f('--metrics-host', config.metricsHost, '127.0.0.1')
  }

  f('--drain-timeout', config.drainTimeout, 30)
  if (config.rendezvousPort) {
    f('--rendezvous-port', config.rendezvousPort, 0)
    f('--rendezvous-ttl', config.rendezvousTtl, 300)
  }

  if (lines.length === 1) return lines[0]
  return lines.join(' \\\n')
}

// The WebSocket address of the relay `config` describes.
export function relayUrl(config) {
  const host = config.host === '0.0.0.0' ? 'localhost' : config.host
  return `${config.wsTls ? 'wss' : 'ws'}://${host}:${config.wsPort}`
}

// Problems with the settings: those the relay would refuse at startup, and a
// relay nobody can log in to.
export function relayProblems(config) {
  const problems = []
  if (config.wsTls && !(config.certPath && config.keyPath)) {
    problems.push('--ws-tls needs a certificate and a key (Transports)')
  }
  if (config.wsTls && config.noWebsocket) {
    problems.push('--ws-tls with --no-websocket: nothing to serve over TLS')
  }
  if (config.maxQueuedBytes < 65536) {
    problems.push('--max-queued-bytes must be at least 65536')
  }
  if (config.maxQueuedMessages < 16) {
    problems.push('--max-queued-messages must be at least 16')
  }
  if (config.persistEnabled && !(config.persistInterval >= 1)) {
    problems.push('--persist-interval must be at least 1')
  }
  if (config.authEnabled && !config.appConfigEnabled && !config.adminTokenPath) {
    problems.push('Nobody can get a token: enable App Config, or give an Admin Token Path (Auth)')
  }
  if (config.authEnabled && !(config.tokenTtl >= 1)) problems.push('--token-ttl must be at least 1')
  if (config.quicEnabled && !(config.certPath && config.keyPath)) {
    problems.push('--quic-port needs a certificate and a key (Transports)')
  }
  if (config.clusterEnabled && !config.natsUrl) problems.push('a cluster needs a NATS URL')
  if (config.adminPort && !config.authEnabled) problems.push('--admin-port needs auth')
  if (config.clusterEnabled && config.stateBackend === 'kv' && config.persistEnabled) {
    problems.push('--state-backend kv keeps params in NATS: turn off --persist')
  }
  return problems
}
