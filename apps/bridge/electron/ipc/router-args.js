// Command line for the bundled `clasp-router` (tools/clasp-router).
//
// That binary takes listen, name, announce, auth mode, tokens and
// max-sessions. The router form also offers relay options (auth server,
// TTLs, persistence, journal, federation, health, metrics, QUIC, MQTT,
// OSC, rules); the app used to pass them as flags, which this binary
// refuses, so a router with any of them set failed to start with a clap
// error in its log. Now those options are named in a clear error instead,
// and nothing is passed that the binary does not take.

/** Options of the router form that the bundled router does not have. */
const UNSUPPORTED = [
  ['sessionTimeout', 'session timeout'],
  ['authPort', 'auth server port'],
  ['authDb', 'auth database'],
  ['adminTokenPath', 'admin token path'],
  ['tokenTtl', 'token TTL'],
  ['corsOrigin', 'CORS origin'],
  ['quicEnabled', 'QUIC'],
  ['mqttBridgeEnabled', 'MQTT server'],
  ['oscBridgeEnabled', 'OSC server'],
  ['noTtl', 'TTL settings'],
  ['paramTtl', 'TTL settings'],
  ['signalTtl', 'TTL settings'],
  ['persistEnabled', 'persistence'],
  ['journalEnabled', 'journal'],
  ['federationEnabled', 'federation'],
  ['healthEnabled', 'health endpoint'],
  ['metricsEnabled', 'metrics endpoint'],
  ['drainTimeout', 'drain timeout'],
  ['rendezvousPort', 'rendezvous server'],
  ['rendezvousTtl', 'rendezvous server'],
  ['rulesPath', 'rules'],
];

/** A Studio code as CPSK tokens are written; undefined for none. */
function studioToken(token) {
  const t = String(token || '').trim();
  if (!t) return undefined;
  return t.startsWith('cpsk_') ? t : `cpsk_${t}`;
}

function isSet(v) {
  return v !== undefined && v !== null && v !== false && v !== '';
}

/** Host and port of a `host:port` address; "localhost" means loopback only. */
function listenAddress(address) {
  const addr = address || 'localhost:7330';
  const i = addr.lastIndexOf(':');
  const host = i > 0 ? addr.slice(0, i) : addr;
  const port = i > 0 ? addr.slice(i + 1) : '7330';
  // [::1]:7330 names an IPv6 host; the brackets are not part of it.
  const bare = host.replace(/^\[(.*)\]$/, '$1');
  return { host: bare === 'localhost' ? '127.0.0.1' : bare, port };
}

/**
 * Arguments for `clasp-router`, or an Error naming the options it lacks.
 * `tokenFilePath` is where the caller wrote `config.tokenFileContent`.
 */
function routerArgs(config, tokenFilePath) {
  const missing = [...new Set(UNSUPPORTED.filter(([k]) => isSet(config[k])).map(([, label]) => label))];
  if (missing.length) {
    throw new Error(
      `The bundled router does not support: ${missing.join(', ')}. ` +
        'Turn these off, or run the CLASP relay for them.'
    );
  }
  const { host, port } = listenAddress(config.address);
  const args = ['--listen', host.includes(':') ? `[${host}]:${port}` : `${host}:${port}`, '--name', config.name || 'CLASP Bridge Server'];
  // mDNS tells the whole network the router is here: only when asked.
  if (config.announce === true) args.push('--announce');
  if (isSet(config.maxSessions)) args.push('--max-sessions', String(config.maxSessions));
  if (config.authEnabled && config.tokenFileContent && tokenFilePath) {
    args.push('--auth-mode', 'authenticated', '--token-file', tokenFilePath);
  } else if (config.token) {
    // The router takes only CPSK tokens; the app's devices send the same.
    args.push('--auth-mode', 'authenticated', '--token', studioToken(config.token));
  }
  return args;
}

module.exports = { routerArgs, listenAddress, studioToken, UNSUPPORTED };
