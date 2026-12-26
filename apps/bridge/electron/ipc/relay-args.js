// Command line for the Studio when it runs on the bundled CLASP relay: every
// option of the Studio sheet (and of the older router form, whose saved
// settings keep working) becomes a relay flag. Files the relay reads (the
// code, rules, app config) are returned for the caller to write first.
//
// Pure: no file system, no Electron, so it is tested on its own.

const path = require('path');
const { listenAddress, studioToken } = require('./router-args');

function isSet(v) {
  return v !== undefined && v !== null && v !== false && v !== '';
}

function num(v) {
  const n = Number(v);
  return Number.isFinite(n) ? n : undefined;
}

/**
 * The code of a Studio run here, or undefined when it asks for none. Older
 * routers kept a list of tokens: the first one is the code.
 */
function codeOf(config) {
  if (config.authEnabled === false) return undefined;
  const line = String(config.tokenFileContent || '')
    .split('\n')
    .map((l) => l.trim())
    .find((l) => l && !l.startsWith('#'));
  return studioToken(config.token || (line ? line.split(/\s+/)[0] : ''));
}

/**
 * `{ args, files, authPort }` for `clasp-relay`. `dir` is a folder of this
 * Studio's own (auth database, console data, state), made by the caller.
 * Throws when an option cannot work, naming it.
 */
/**
 * A flag and text someone typed. Text that starts with "-" goes in the
 * flag's own argument, or the relay would read it as a flag of its own.
 */
function text(flag, value) {
  const v = String(value);
  return v.startsWith('-') ? [`${flag}=${v}`] : [flag, v];
}

function relayArgs(config, dir) {
  const { host, port } = listenAddress(config.address);
  const files = [];
  const args = ['--host', host, '--ws-port', String(port), ...text('--name', config.name || 'CLASP Bridge Studio')];
  const file = (name, content, mode = 0o600) => {
    const p = path.join(dir, name);
    files.push({ path: p, content, mode });
    return p;
  };

  if (config.announce === true) args.push('--announce');

  // Limits. A Studio on one's own computer has no use for the relay's
  // public default of 1000 operations a second per client: one lighting
  // universe sends more.
  args.push('--rate-limit', String(num(config.rateLimit) ?? 0));
  if (isSet(config.maxSessions)) args.push('--max-sessions', String(config.maxSessions));
  if (isSet(config.sessionTimeout)) args.push('--session-timeout', String(config.sessionTimeout));

  // Values stay until changed, unless the Studio is told to forget them.
  const paramTtl = num(config.paramTtl);
  const signalTtl = num(config.signalTtl);
  if (config.noTtl || (paramTtl === undefined && signalTtl === undefined)) {
    args.push('--no-ttl');
  } else {
    if (paramTtl !== undefined) args.push('--param-ttl', String(paramTtl));
    if (signalTtl !== undefined) args.push('--signal-ttl', String(signalTtl));
  }

  // The code: the relay's admin token, so the Bridge's own devices and any
  // app given the code have full access. Nobody can sign up or get a guest
  // token unless the Studio's access settings say so.
  const token = codeOf(config);
  const access = config.useAppConfig && isSet(config.appConfigContent);
  // Signing in turns the relay's guard on for everyone, the Bridge's own
  // devices too: they get in with the code, so there must be one.
  if (access && !token) throw new Error('Access settings need the Studio to ask for a code: turn on "Ask for a code" first');
  let authPort;
  if (token || access || isSet(config.authPort)) {
    authPort = num(config.authPort) ?? Number(port) + 20;
    args.push('--auth-port', String(authPort), '--auth-db', path.join(dir, 'auth.db'));
    if (token) args.push('--admin-token', file('code', token + '\n'));
    if (!(access && config.allowSignups)) args.push('--no-register');
    if (!(access && config.allowGuests)) args.push('--no-guest');
    if (isSet(config.tokenTtl)) args.push('--token-ttl', String(config.tokenTtl));
    if (isSet(config.corsOrigin)) args.push(...text('--cors-origin', config.corsOrigin));
  }
  if (access) args.push('--app-config', file('app-config.json', config.appConfigContent));

  // Rules: the ones written in the app, or a rules file picked by hand.
  if (config.useRules && isSet(config.rulesContent)) {
    args.push('--rules', file('rules.json', config.rulesContent));
  } else if (isSet(config.rulesPath)) {
    args.push(...text('--rules', config.rulesPath));
  }

  // Doors for gear that speaks MQTT or OSC itself.
  if (config.mqttBridgeEnabled) {
    args.push('--mqtt-port', String(num(config.mqttBridgePort) ?? 1883));
    if (isSet(config.mqttBridgeNamespace)) args.push(...text('--mqtt-namespace', config.mqttBridgeNamespace));
    if (token) {
      // Sensors on the local network seldom have TLS or a password.
      args.push('--allow-plaintext-mqtt');
      if (config.mqttAnonymous !== false) args.push('--allow-anonymous-mqtt');
    }
  }
  if (config.oscBridgeEnabled) {
    args.push('--osc-port', String(num(config.oscBridgePort) ?? 8000));
    if (isSet(config.oscBridgeNamespace)) args.push(...text('--osc-namespace', config.oscBridgeNamespace));
    // OSC has no passwords; the sheet says so.
    if (token) args.push('--allow-unauthenticated-osc');
  }

  // QUIC needs a certificate.
  if (config.quicEnabled) {
    if (!isSet(config.certPath) || !isSet(config.keyPath)) {
      throw new Error('QUIC needs a certificate and its key: pick both, or turn QUIC off.');
    }
    args.push('--quic-port', String(num(config.quicPort) ?? 7331), ...text('--cert', config.certPath), ...text('--key', config.keyPath));
  }

  // Memory: a snapshot file, a journal (SQLite or DefraDB).
  if (config.persistEnabled) {
    args.push(...text('--persist', isSet(config.persistPath) ? config.persistPath : path.join(dir, 'state.json')));
    if (isSet(config.persistInterval)) args.push('--persist-interval', String(config.persistInterval));
  }
  if (config.journalEnabled) {
    if (config.journalBackend === 'defra') {
      if (!isSet(config.defraUrl)) throw new Error('A DefraDB journal needs the address of a DefraDB node.');
      // --journal turns the journal on; the defra backend does not use the path.
      args.push('--journal', path.join(dir, 'journal.db'), '--journal-backend', 'defra', ...text('--defra-url', config.defraUrl));
    } else if (config.journalMemory) {
      args.push('--journal-memory');
    } else {
      args.push(...text('--journal', isSet(config.journalPath) ? config.journalPath : path.join(dir, 'journal.db')));
    }
  }

  // Joining a hub elsewhere.
  if (config.federationEnabled) {
    if (!isSet(config.federationHub)) throw new Error('Federation needs the address of the hub to join.');
    args.push(...text('--federation-hub', config.federationHub));
    if (isSet(config.federationId)) args.push(...text('--federation-id', config.federationId));
    if (isSet(config.federationToken)) args.push(...text('--federation-token', config.federationToken));
  }

  // Operations.
  if (config.consoleEnabled) {
    args.push('--console', '--console-bind', `127.0.0.1:${num(config.consolePort) ?? 7380}`, '--console-data', path.join(dir, 'console'));
  }
  if (config.healthEnabled) args.push('--health-port', String(num(config.healthPort) ?? 8080));
  if (config.metricsEnabled) args.push('--metrics-port', String(num(config.metricsPort) ?? 9090));
  // The relay's own 30 seconds is for a server; a Studio stops with the app.
  args.push('--drain-timeout', String(isSet(config.drainTimeout) ? config.drainTimeout : 3));
  // A 4.5 router could run a rendezvous server; this Studio has none. It
  // starts without it rather than not at all.
  const notes = [];
  if (isSet(config.rendezvousPort)) {
    notes.push('This Studio has no rendezvous server; the rendezvous port saved before 5.1 is not used. Run clasp-relay with --rendezvous-port for one.');
  }

  return { args, files, authPort, notes };
}

module.exports = { relayArgs, studioToken, codeOf };
